"""Tests of scripts/compare-devices.py: how it reads images and traces, without a GPU or a Yuna.

Run by scripts/check.sh, or alone: python3 -I scripts/test_compare_devices.py
"""

import importlib.util
import struct
import unittest
import zlib
from pathlib import Path

_SPEC = importlib.util.spec_from_file_location(
    "compare_devices", Path(__file__).parent / "compare-devices.py"
)
compare = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(compare)

WIDTH, EACH = 5, 4


def image(change=0, width=WIDTH):
    """An image's rows, one for each filter a PNG has, its last byte moved by `change`."""
    rows = [bytes((x * 37 + y * 91) % 256 for x in range(width * EACH)) for y in range(5)]
    rows[-1] = rows[-1][:-1] + bytes([rows[-1][-1] ^ change])
    return rows


def png(rows):
    """`rows` as a PNG, its row number y written with filter y."""
    data, above = b"", bytes(len(rows[0]))
    for kind, row in enumerate(rows):
        data += bytes([kind])
        for at, value in enumerate(row):
            left = row[at - EACH] if at >= EACH else 0
            corner = above[at - EACH] if at >= EACH else 0
            up = above[at]
            estimate = left + up - corner
            nearest = min((left, up, corner), key=lambda near: abs(estimate - near))
            guess = [0, left, up, (left + up) // 2, nearest][kind]
            data += bytes([(value - guess) % 256])
        above = row

    def chunk(name, body):
        checksum = struct.pack(">I", zlib.crc32(name + body))
        return struct.pack(">I", len(body)) + name + body + checksum

    header = struct.pack(">IIBBBBB", len(rows[0]) // EACH, len(rows), 8, 6, 0, 0, 0)
    middle = zlib.compress(data)
    parts = chunk(b"IDAT", middle[:7]) + chunk(b"IDAT", middle[7:])
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + parts + chunk(b"IEND", b"")


class Images(unittest.TestCase):
    def test_each_filter_of_a_png_is_undone(self):
        self.assertEqual(compare.pixels(png(image())), (WIDTH, EACH, image()))

    def test_one_byte_apart_is_seen(self):
        self.assertEqual(compare.farthest(png(image()), png(image())), (0, 0))
        self.assertEqual(compare.farthest(png(image()), png(image(change=1))), (1, 1))

    def test_images_of_two_sizes_are_never_alike(self):
        with self.assertRaises(SystemExit):
            compare.farthest(png(image()), png(image(width=6)))


def shown(gpu_trace, gpu_log="", picture=None):
    """What two devices showed of one program: alike, unless an argument says otherwise."""
    seen = picture or png(image(width=40))
    linear = "zwp_linux_buffer_params_v1#30.add(fd 12, 0, 0, 5120, 0, 0)\n"
    return {
        "lavapipe": ({"it": (seen, linear)}, ""),
        "a GPU": ({"it": (seen, gpu_trace)}, gpu_log),
    }


class Faults(unittest.TestCase):
    TILED = "zwp_linux_buffer_params_v1#30.add(fd 12, 0, 0, 5120, 33554432, 533253)\n"
    LINEAR = "zwp_linux_buffer_params_v1#30.add(fd 12, 0, 0, 5120, 0, 0)\n"

    def test_alike_is_no_fault(self):
        self.assertEqual(compare.faults(shown(self.TILED)), [])

    def test_what_proves_nothing_is_a_fault(self):
        missing = "2026-12-25T00:00:00Z  WARN yuna::scene: a frame lacks buffers\n"
        blank = png([bytes(160)] * 5)
        for case, faults in [
            (shown(""), 2),
            (shown(self.LINEAR), 1),
            (shown(self.TILED, gpu_log=missing), 1),
            (shown(self.TILED, picture=blank), 1),
        ]:
            self.assertEqual(len(compare.faults(case)), faults)


class Traces(unittest.TestCase):
    def test_a_modifier_is_read_from_its_two_halves(self):
        trace = (
            "[1.0]  -> zwp_linux_dmabuf_v1#9.create_params(new id zwp_linux_buffer_params_v1#30)\n"
            "[1.1]  -> zwp_linux_buffer_params_v1#30.add(fd 12, 0, 0, 5120, 33554432, 533253)\n"
            "[1.2]  -> wl_surface#3.commit()\n"
        )
        self.assertEqual(compare.shared(trace), {33554432 << 32 | 533253})
        self.assertEqual(compare.shared("[1.0]  -> wl_shm#4.create_pool(fd 3, 64)"), set())


if __name__ == "__main__":
    unittest.main()
