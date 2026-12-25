#!/usr/bin/env python3
"""Draws the same things through Vulkan on the processor (lavapipe) and on a GPU, and says whether
they are alike. An agent runs it by hand, at each milestone that changes the renderer; no test and
no CI does, since it opens the GPU's render node (never a display):

    nix develop -c scripts/compare-devices.py [renderD128 ...]

On every GPU of the machine unless some are named: an error may show on one alone.

Two parts:

1. The renderer's drawing tests (crates/yuna-render/tests/drawing), on the GPU: each image is held
   to the same model as lavapipe's, under Vulkan's validation layer.
2. Real programs that draw on the GPU, shown by a Yuna on lavapipe, then by one on the GPU: what
   each shows is captured, and compared pixel by pixel. The programs draw the same image each time;
   the buffer they share differs, linear for lavapipe, in the GPU's own layout for the GPU.

It exits with 1 if anything differs by more than one level of 255, and if the comparison proves
nothing: a program that shared no dmabuf, a window missing, a buffer Yuna says it could not draw, or
no buffer in a layout of the GPU's own.

On a loaded machine, GTK 4's image alone may differ by a few letters, about one run in six: its
buffer already holds the wrong letters when the GPU says it is drawn, and never changes after
(docs/measurements.md, M2.8d2). The fault is GTK's or Mesa's: run it again.
"""

import base64
import json
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import zlib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

# How far apart the same pixel may be: each device rounds a blend its own way.
TOLERANCE = 1
SIZE = {"width": 1920, "height": 1080, "rate": 60, "scale": 1.5}
# How long a program may take to show its last image.
PATIENCE = 10
# The layout of an image row after row, by its DRM modifier.
LINEAR = 0


def picture(path):
    """Writes a PNG a program shows: every level of each colour, and hard edges."""
    side = 256
    rows = b"".join(
        b"\0" + b"".join(bytes((x, y, (x ^ y) & 255)) for x in range(side)) for y in range(side)
    )

    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    header = struct.pack(">IIBBBBB", side, side, 8, 2, 0, 0, 0)
    data = chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")
    Path(path).write_bytes(b"\x89PNG\r\n\x1a\n" + data)


def programs(image):
    """Each program drawn on the GPU whose image comes to rest: its name and its command."""
    mpv = ["mpv", "--no-config", "--vo=gpu-next", "--gpu-api=vulkan", "--gpu-context=waylandvk"]
    mpv += ["--audio=no", "--pause", "--osc=no", "--osd-level=0", "--keep-open=yes", image]
    return {"GTK 4": ["gtk4-demo"], "mpv": mpv}


def environment_of_programs(home, node):
    """What the programs are given, and nothing of the machine's settings: every GPU driver, not
    lavapipe, and the GPU of `node` first, so that they draw on it whichever device Yuna draws
    on."""
    gpu = Path("/sys/class/drm", node, "device")
    vendor_and_device = [(gpu / name).read_text().strip() for name in ("vendor", "device")]
    settings = home / "config" / "gtk-4.0"
    settings.mkdir(parents=True)
    still = "[Settings]\ngtk-cursor-blink=false\ngtk-enable-animations=false\n"
    (settings / "settings.ini").write_text(still)
    lavapipe = Path(os.environ["YUNA_LAVAPIPE_ICD"])
    drivers = [d for d in Path(os.environ["YUNA_VULKAN_DRIVERS"]).iterdir() if d != lavapipe]
    return {
        "PATH": os.environ["YUNA_APPLICATIONS_PATH"],
        "HOME": str(home),
        "XDG_CONFIG_HOME": str(home / "config"),
        "XDG_CACHE_HOME": str(home / "cache"),
        "XDG_DATA_HOME": str(home / "data"),
        "XDG_STATE_HOME": str(home / "state"),
        "XDG_CONFIG_DIRS": str(home / "none"),
        "XDG_DATA_DIRS": str(home / "none"),
        "FONTCONFIG_FILE": os.environ["YUNA_FONTS_CONF"],
        "LD_LIBRARY_PATH": os.environ["LD_LIBRARY_PATH"],
        "VK_DRIVER_FILES": ":".join(map(str, sorted(drivers))),
        "VK_LOADER_LAYERS_DISABLE": "~implicit~",
        "VK_LOADER_DEVICE_SELECT": ":".join(vendor_and_device),
        "GDK_BACKEND": "wayland",
        "GSK_RENDERER": "vulkan",
        "GTK_A11Y": "none",
        "WAYLAND_DEBUG": "client",
    }


class Yuna:
    """A headless Yuna, asked through its MCP server."""

    def __init__(self, program, arguments, environment, renderer="vulkan"):
        # A file, not a pipe: nobody reads the log before the end, and a full pipe would stop Yuna.
        self.log = tempfile.TemporaryFile()
        self.process = subprocess.Popen(
            [program, "mcp", f"--renderer={renderer}", *arguments],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=self.log,
            env=environment,
        )
        self.asked = 0
        client = {"name": "compare-devices", "version": "1"}
        about = {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": client}
        self.ask("initialize", about)
        self.send({"jsonrpc": "2.0", "method": "notifications/initialized"})
        self.seat = self.tool("seat", action="create", **SIZE)["seat"]

    def send(self, message):
        self.process.stdin.write(json.dumps(message).encode() + b"\n")
        self.process.stdin.flush()

    def ask(self, method, parameters):
        self.asked += 1
        self.send({"jsonrpc": "2.0", "id": self.asked, "method": method, "params": parameters})
        for line in self.process.stdout:
            answer = json.loads(line)
            if answer.get("id") == self.asked:
                return answer["result"]
        raise SystemExit("Yuna stopped:\n" + self.stop())

    def call(self, name, **arguments):
        result = self.ask("tools/call", {"name": name, "arguments": arguments})
        if result.get("isError"):
            raise SystemExit(f"{name} failed: {result['content']}")
        return result

    def tool(self, name, **arguments):
        return json.loads(self.call(name, **arguments)["content"][0]["text"])

    def capture(self):
        content = self.call("capture", seat=self.seat, size="physical")["content"]
        image = next(part for part in content if part["type"] == "image")
        return base64.b64decode(image["data"])

    def show(self, command, variables):
        """Starts `command` alone on the seat, and returns its last image and the trace of its
        Wayland requests."""
        started = self.tool(
            "spawn", action="start", seat=self.seat, command=command, env=variables
        )
        number, log = started["program"]["id"], Path(started["program"]["log"])
        wait = PATIENCE * 1000
        if not self.tool("windows", seat=self.seat, wait_ms=wait)["windows"]:
            raise SystemExit(f"{command[0]} opened no window:\n" + log.read_text()[-4000:])
        image = self.settled(command[0])
        self.tool("spawn", action="stop", seat=self.seat, program=number, force=True)
        until = time.monotonic() + PATIENCE
        while self.tool("windows", seat=self.seat)["windows"]:
            if time.monotonic() > until:
                raise SystemExit(f"{command[0]} did not stop")
            time.sleep(0.05)
        return image, log.read_text()

    def settled(self, name):
        """The seat's image once it no longer changes for a second."""
        until = time.monotonic() + PATIENCE
        last, since = self.capture(), time.monotonic()
        while time.monotonic() - since < 1:
            if time.monotonic() > until:
                raise SystemExit(f"{name} never stops drawing")
            time.sleep(0.1)
            image = self.capture()
            if image != last:
                last, since = image, time.monotonic()
        return last

    def stop(self):
        """Stops it, and returns its log."""
        self.process.communicate(timeout=PATIENCE)
        self.log.seek(0)
        return self.log.read().decode()


def pixels(png):
    """A PNG of 8 bits a colour, without interlacing, as its width, its bytes a pixel and its
    rows."""
    at, data, header = 8, b"", None
    while at < len(png):
        length, kind = struct.unpack(">I4s", png[at : at + 8])
        body = png[at + 8 : at + 8 + length]
        if kind == b"IHDR":
            header = struct.unpack(">IIBBBBB", body)
        elif kind == b"IDAT":
            data += body
        at += length + 12
    width, height, depth, colours, _, _, interlaced = header
    assert (depth, interlaced) == (8, 0) and colours in (2, 6), header
    each = {2: 3, 6: 4}[colours]
    raw, stride = zlib.decompress(data), width * each
    rows, above = [], bytes(stride)
    for y in range(height):
        start = y * (stride + 1)
        above = unfiltered(raw[start], bytearray(raw[start + 1 : start + 1 + stride]), above, each)
        rows.append(bytes(above))
    return width, each, rows


def unfiltered(kind, row, above, each):
    """A row of a PNG as it was before its filter, one of the five the format has."""
    if kind == 0:
        return row
    for at in range(len(row)):
        left = row[at - each] if at >= each else 0
        corner = above[at - each] if at >= each else 0
        if kind == 1:
            guess = left
        elif kind == 2:
            guess = above[at]
        elif kind == 3:
            guess = (left + above[at]) // 2
        else:
            estimate = left + above[at] - corner
            near = [(abs(estimate - v), i) for i, v in enumerate((left, above[at], corner))]
            guess = (left, above[at], corner)[min(near)[1]]
        row[at] = (row[at] + guess) & 255
    return row


def farthest(one, other):
    """How many pixels differ between two images, and by how much at most."""
    if one == other:
        return 0, 0
    (width, each, rows), (other_width, other_each, other_rows) = pixels(one), pixels(other)
    if (width, each, len(rows)) != (other_width, other_each, len(other_rows)):
        raise SystemExit("the two images have not the same size")
    count, most = 0, 0
    for row, other_row in zip(rows, other_rows):
        if row == other_row:
            continue
        for at in range(0, len(row), each):
            apart = max(abs(a - b) for a, b in zip(row[at : at + each], other_row[at : at + each]))
            count += apart > 0
            most = max(most, apart)
    return count, most


def shared(trace):
    """The modifiers of the dmabufs a program shared, by the trace of its requests."""
    found = set()
    for line in trace.splitlines():
        if "zwp_linux_buffer_params_v1" in line and ".add(" in line:
            high, low = line[line.rindex("(") + 1 : line.rindex(")")].split(", ")[-2:]
            found.add(int(high) << 32 | int(low))
    return found


def is_blank(png):
    """Whether an image has fewer colours than any program shown here: its windows are missing."""
    _, each, rows = pixels(png)
    found = set()
    for row in rows:
        found.update(row[at : at + each] for at in range(0, len(row), each))
        if len(found) > 16:
            return False
    return True


def complaints(log):
    """What Yuna's log says it could not draw: a frame that lacks a buffer is drawn without it."""
    parts = ("yuna::scene", "yuna::frames", "yuna::dmabuf")
    return [
        line
        for line in log.splitlines()
        if (" WARN " in line or " ERROR " in line) and any(part in line for part in parts)
    ]


def faults(shown):
    """Why the devices are not alike, or were not compared; nothing when they are alike. `shown`
    gives for lavapipe, then for the GPU, each program's image and trace, and Yuna's log."""
    found = [f"{device}: {line}" for device, (_, log) in shown.items() for line in complaints(log)]
    (on_processor, _), (on_gpu, _) = shown.values()
    layouts = set()
    for name in on_processor:
        both = [on_processor[name], on_gpu[name]]
        count, most = farthest(both[0][0], both[1][0])
        modifiers = [shared(trace) for _, trace in both]
        layouts |= modifiers[1]
        said = " and ".join(", ".join(map(hex, sorted(some))) or "none" for some in modifiers)
        print(f"{name}: {count} pixels differ, by {most} levels at most; layouts {said}")
        if most > TOLERANCE:
            found.append(f"{name}: its images differ")
        if is_blank(both[0][0]) or is_blank(both[1][0]):
            found.append(f"{name}: an image shows no window")
        if not all(modifiers):
            found.append(f"{name}: it shared no dmabuf")
    # One program alone may have a reason to share a linear one: mpv does when it draws on another
    # GPU.
    if not layouts - {LINEAR}:
        found.append("no program shared a dmabuf in a layout of the GPU's own")
    return found


def show_on_both(node, program):
    """What a Yuna on lavapipe, then one on the GPU of `node`, show of the same programs, drawn on
    that GPU: for each, each program's image and trace, and Yuna's log."""
    folder = Path(tempfile.mkdtemp(prefix="yuna-devices-"))
    try:
        image = str(folder / "levels.png")
        picture(image)
        runtime = folder / "runtime"
        runtime.mkdir(mode=0o700)
        environment = {
            **os.environ,
            "XDG_RUNTIME_DIR": str(runtime),
            "VK_DRIVER_FILES": os.environ["YUNA_VULKAN_DRIVERS"],
            "VK_LOADER_LAYERS_DISABLE": "~implicit~",
        }
        environment.pop("WAYLAND_DISPLAY", None)
        environment.pop("DISPLAY", None)
        variables = environment_of_programs(folder / "home", node)
        devices = {"lavapipe": [], node: [f"--gpu=/dev/dri/{node}"]}

        def shown_by(arguments):
            yuna = Yuna(program, arguments, environment)
            images = {
                name: yuna.show(command, variables) for name, command in programs(image).items()
            }
            return images, yuna.stop()

        with ThreadPoolExecutor() as both:
            return dict(zip(devices, both.map(shown_by, devices.values())))
    finally:
        shutil.rmtree(folder)


def are_alike(node, shown, target):
    """Says how the devices compare; their images and logs are kept in `target` when they are not
    alike."""
    print(f"==> The same programs, shown by lavapipe and by {node}")
    for _, log in shown.values():
        print(next(line for line in log.splitlines() if "draws through Vulkan" in line))
    found = faults(shown)
    for fault in found:
        print(f"NOT ALIKE: {fault}")
    if found:
        for device, (images, log) in shown.items():
            for name, (png, trace) in images.items():
                path = Path(target, f"compare-{node}-{name.replace(' ', '-')}-{device}")
                path.with_suffix(".png").write_bytes(png)
                path.with_suffix(".log").write_text(trace + log)
                print(f"  {path}.png and .log")
    return not found


def main():
    nodes = sys.argv[1:] or sorted(node.name for node in Path("/dev/dri").glob("renderD*"))
    if not os.environ.get("YUNA_DEV_SHELL"):
        raise SystemExit("run it inside the shell: nix develop -c scripts/compare-devices.py")
    if not nodes:
        raise SystemExit("this machine has no GPU: nothing to compare")
    os.chdir(Path(__file__).parent.parent)
    for node in nodes:
        print(f"==> The renderer's drawing tests, on {node}, but those of imports", flush=True)
        drawing = ["cargo", "test", "--locked", "-p", "yuna-render", "--test", "drawing"]
        subprocess.run(drawing, env={**os.environ, "YUNA_DRAW_ON": node}, check=True)
    build = ["cargo", "build", "--locked", "-p", "yuna", "-p", "yuna-process", "--bins"]
    subprocess.run(build, check=True)
    target = os.environ.get("CARGO_TARGET_DIR", "target")
    program = str(Path(target, "debug", "yuna").resolve())
    with ThreadPoolExecutor() as gpus:
        shown = list(gpus.map(lambda node: show_on_both(node, program), nodes))
    alike = [are_alike(node, images, target) for node, images in zip(nodes, shown)]
    sys.exit(not all(alike))


if __name__ == "__main__":
    main()
