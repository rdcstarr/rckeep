#!/usr/bin/env python3
"""Draws the menu bar glyph: the letter of `icon.svg` with its keyhole cut out, black on transparent, as `tray.png` (18 px)
and `tray@2x.png` (36 px).

Run from anywhere: `python3 -I src-tauri/icons/generate-tray-icons.py`. It needs only the standard
library and always writes the same bytes. macOS treats the black pixels as a template image and
recolours them for the menu bar's light or dark appearance.
"""

import re
import struct
import zlib
from pathlib import Path

FOLDER = Path(__file__).resolve().parent
SUPERSAMPLE = 8
CURVE_STEPS = 16
# How much of the square's height the letter takes: 15 of the 18 points.
HEIGHT = 15 / 18


def outline(data, shift):
    """The points of a path of absolute M, L, C and Z commands, curves flattened, moved by `shift`."""
    points = []
    for command, numbers in re.findall(r"([MLCZ])([^MLCZ]*)", data):
        values = [float(number) for number in re.findall(r"-?\d+(?:\.\d+)?", numbers)]
        pairs = [(values[i] + shift[0], values[i + 1] + shift[1]) for i in range(0, len(values), 2)]
        if command in "ML":
            points += pairs
        elif command == "C":
            start, (first, second, end) = points[-1], pairs
            for step in range(1, CURVE_STEPS + 1):
                t = step / CURVE_STEPS
                u = 1 - t
                points.append(tuple(
                    u**3 * start[axis] + 3 * u * u * t * first[axis] + 3 * u * t * t * second[axis] + t**3 * end[axis]
                    for axis in (0, 1)))
    return points


def shapes():
    """The outlines of the letter and of its keyhole, in the same units."""
    letter, keyhole = re.findall(r'<path fill="#\w+"(?: transform="translate\(([^)]*)\)")? d="(M [^"]*)"',
                                 FOLDER.joinpath("icon.svg").read_text())
    return [outline(data, [float(part) for part in shift.split()] if shift else (0, 0)) for shift, data in (letter, keyhole)]


def inside(point, polygon):
    """Whether `point` is inside `polygon`, by the even-odd rule."""
    x, y = point
    result = False
    for (ax, ay), (bx, by) in zip(polygon, polygon[1:] + polygon[:1]):
        if (ay > y) != (by > y) and x < (bx - ax) * (y - ay) / (by - ay) + ax:
            result = not result
    return result


def render(size):
    """The PNG bytes of the glyph at `size` pixels square."""
    letter, keyhole = shapes()
    left, right = min(x for x, _ in letter), max(x for x, _ in letter)
    top, bottom = min(y for _, y in letter), max(y for _, y in letter)
    scale = (bottom - top) / (size * HEIGHT)
    origin = ((left + right - size * scale) / 2, (top + bottom - size * scale) / 2)
    rows = []
    for y in range(size):
        row = bytearray([0])
        for x in range(size):
            covered = 0
            for sy in range(SUPERSAMPLE):
                for sx in range(SUPERSAMPLE):
                    point = (origin[0] + (x + (sx + 0.5) / SUPERSAMPLE) * scale,
                             origin[1] + (y + (sy + 0.5) / SUPERSAMPLE) * scale)
                    if inside(point, letter) and not inside(point, keyhole):
                        covered += 1
            row += bytes([0, 0, 0, round(255 * covered / SUPERSAMPLE**2)])
        rows.append(bytes(row))

    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    header = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(b"".join(rows), 9)) + chunk(b"IEND", b"")


if __name__ == "__main__":
    FOLDER.joinpath("tray.png").write_bytes(render(18))
    FOLDER.joinpath("tray@2x.png").write_bytes(render(36))
