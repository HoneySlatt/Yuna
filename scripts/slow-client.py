#!/usr/bin/env python3
"""Shows a program that keeps a GPU busy tens of milliseconds an image beside a light one, and says
how long Yuna's frames took: a client's late drawing should hold none (ADR-0211), nor a frame hold
Yuna's event loop (ADR-0226). An agent runs it by hand; no test and no CI does, since it opens the
GPUs' render nodes (never a display):

    nix develop -c scripts/slow-client.py [loops]

For each GPU Yuna draws on and each the slow program draws on, with each renderer: the time of
Yuna's frames, how long one held Yuna's event loop, how many times Yuna woke for a client's fence,
and how many images the slow program showed. `loops` is the work of each of its pixels (3000 by
default).

It exits with 1 if Yuna waited for no fence: the run then proves nothing. The times are to be read,
not checked: on one GPU, Yuna's drawing also waits its turn behind the program's, and whatever else
the machine does shows in them.
"""

import importlib.util
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.dont_write_bytecode = True
_SPEC = importlib.util.spec_from_file_location(
    "compare_devices", Path(__file__).parent / "compare-devices.py"
)
devices = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(devices)

LOOPS = 3000
SECONDS = 4
MPV = ["mpv", "--no-config", "--audio=no", "--osc=no", "--osd-level=0"]
SHADER = """//!HOOK OUTPUT
//!BIND HOOKED
//!DESC slow
vec4 hook() {
    vec4 colour = HOOKED_tex(HOOKED_pos);
    float a = colour.r;
    for (int i = 0; i < LOOPS; i++) a = fract(sin(a * 12.9898 + float(i)) * 43758.5453);
    return vec4(colour.rgb + a * 0.01, 1.0);
}
"""


def mpvs_name(node, variables):
    """The GPU of `node` as mpv names it: its UUID, found by its PCI identifiers."""
    gpu = Path("/sys/class/drm", node, "device")
    vendor, device = ((gpu / name).read_text().strip()[2:] for name in ("vendor", "device"))
    listed = subprocess.run(
        [*MPV, "--vulkan-device=help"], env=variables, capture_output=True, text=True
    ).stdout
    found = re.search(rf"PCI ID {vendor}:{device}, UUID ([0-9a-f-]+)", listed)
    if not found:
        raise SystemExit(f"mpv finds no Vulkan driver for {node}:\n{listed}")
    return found[1]


def frame_times(log, field):
    """What each frame's record says under `field`, in milliseconds, in order of length."""
    plain = re.sub(r"\x1b\[[0-9;]*m", "", log)
    found = re.findall(rf"frame drawn.*?\b{field}=(\d+)", plain)
    return sorted(int(microseconds) / 1000 for microseconds in found)


def show(program, renderer, node, clients_node, loops):
    """Runs the two programs, drawn on the GPU of `clients_node`, in a Yuna on that of `node`, and
    says what came of it. False when Yuna waited for no fence."""
    folder = Path(tempfile.mkdtemp(prefix="yuna-slow-"))
    try:
        shader = folder / "slow.glsl"
        shader.write_text(SHADER.replace("LOOPS", str(loops)))
        runtime = folder / "runtime"
        runtime.mkdir(mode=0o700)
        environment = {
            **os.environ,
            "XDG_RUNTIME_DIR": str(runtime),
            "VK_DRIVER_FILES": os.environ["YUNA_VULKAN_DRIVERS"],
            "VK_LOADER_LAYERS_DISABLE": "~implicit~",
            "YUNA_LOG": "debug",
        }
        environment.pop("WAYLAND_DISPLAY", None)
        environment.pop("DISPLAY", None)
        variables = devices.environment_of_programs(folder / "home", clients_node)
        test_images = "av://lavfi:testsrc=size=640x360:rate=60"
        slow = ["--vo=gpu-next", "--gpu-api=vulkan", "--gpu-context=waylandvk", "--hwdec=no"]
        slow += [f"--vulkan-device={mpvs_name(clients_node, variables)}", "--untimed"]
        slow += [f"--glsl-shaders={shader}"]

        yuna = devices.Yuna(program, [f"--gpu=/dev/dri/{node}"], environment, renderer)
        started = []
        # The slow one first: mpv's shared-memory output may stop on an assertion of its own if
        # another window's opening resizes it as it draws.
        for command in ([*MPV, *slow, test_images], [*MPV, "--vo=wlshm", test_images]):
            started.append(
                yuna.tool("spawn", action="start", seat=yuna.seat, command=command, env=variables)
            )
            yuna.tool("windows", seat=yuna.seat, wait_ms=devices.PATIENCE * 1000)
        time.sleep(SECONDS)
        windows = len(yuna.tool("windows", seat=yuna.seat)["windows"])
        woke = {one["source"]: one["wakes"] for one in yuna.tool("rest")["sources"]}
        trace = Path(started[0]["program"]["log"]).read_text()
        if windows != 2:
            raise SystemExit(f"{windows} windows in place of 2:\n{trace[-4000:]}")
        for one in started:
            number = one["program"]["id"]
            yuna.tool("spawn", action="stop", seat=yuna.seat, program=number, force=True)
        log = yuna.stop()
        times = frame_times(log, "took_us")
        at = lambda part: times[int((len(times) - 1) * part)]
        fences = woke.get("client_fence", 0)
        print(
            f"{renderer} on {node}, the slow program on {clients_node}: {len(times)} frames, "
            f"median {at(0.5):.1f} ms, 99 % under {at(0.99):.1f}, longest {times[-1]:.1f}; "
            f"the event loop held {frame_times(log, 'on_the_loop_us')[-1]:.1f} at most by one; "
            f"woken for {fences} fences; {trace.count('.commit()')} commits of the slow program",
            flush=True,
        )
        return fences > 0
    finally:
        shutil.rmtree(folder)


def main():
    loops = int(sys.argv[1]) if len(sys.argv) > 1 else LOOPS
    nodes = sorted(node.name for node in Path("/dev/dri").glob("renderD*"))
    if not os.environ.get("YUNA_DEV_SHELL"):
        raise SystemExit("run it inside the shell: nix develop -c scripts/slow-client.py")
    if not nodes:
        raise SystemExit("this machine has no GPU")
    os.chdir(Path(__file__).parent.parent)
    # In memory: Yuna writes its log there at each frame, and a busy disk would hold its loop.
    tempfile.tempdir = "/dev/shm"
    build = ["cargo", "build", "--locked", "-p", "yuna", "-p", "yuna-process", "--bins"]
    subprocess.run(build, check=True)
    program = str(Path(os.environ.get("CARGO_TARGET_DIR", "target"), "debug", "yuna").resolve())
    # One after the other: they would slow each other down.
    waited = [
        show(program, renderer, node, clients_node, loops)
        for renderer in ("vulkan", "gles")
        for clients_node in nodes
        for node in nodes
    ]
    if not all(waited):
        raise SystemExit("a run waited for no fence: it proves nothing")


if __name__ == "__main__":
    main()
