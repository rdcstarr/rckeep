#!/usr/bin/env python3
"""Tells how close the icon of a list row is to Finder's own icon and to the flat icon the app draws where it cannot.

Usage: icon-match.py REGION.png REGION_POINTS KIND POINTS SAME.png [OTHER.png ...]
  REGION.png     a screenshot of the row's left edge, the icon somewhere inside it
  REGION_POINTS  how many points wide that screenshot is, which tells the display scale
  KIND           folder, zip or pdf: what the row is
  POINTS         the icon's size in points
  SAME.png       Finder's icon of KIND, drawn at two pixels per point
  OTHER.png      Finder's icons of other kinds
Prints three numbers, each the mean colour difference (0 to 255) of the best placement: to SAME.png, to the nearest
OTHER.png, and to the app's flat icon for KIND. Run with -I; reads PNG files of 8 bits per channel, RGB or RGBA.
"""
import struct
import sys
import zlib

SUPERSAMPLE = 4
INK = 24

# The app's flat icons (KindIcon.tsx), as polygons in its 16 by 16 drawing, painted in order.
DOCUMENT = [(0xC7C7CC, [(3.5, 1.5), (9.1, 1.5), (12.5, 4.9), (12.5, 13), (11, 14.5), (3.5, 14.5), (2, 13), (2, 3)]),
            (0xA1A1A6, [(9.1, 1.5), (9.1, 3.9), (10.1, 4.9), (12.5, 4.9)])]
ZIPPER = [(0x6E6E73, [(x, y), (x + 1.6, y), (x + 1.6, y + 1.2), (x, y + 1.2)])
          for x, y in [(6.6, 6), (6.6, 8.4), (6.6, 10.8), (7.6, 7.2), (7.6, 9.6)]]
FLAT = {
    'folder': [(0x3B9BF5, [(1.5, 4), (3, 2.5), (5.9, 2.5), (7, 3), (7.8, 3.9), (13, 3.9), (14.5, 5.4), (14.5, 12), (13, 13.5),
                           (3, 13.5), (1.5, 12)]),
               (0x6BB5F8, [(1.5, 6.4), (3, 4.9), (13, 4.9), (14.5, 6.4), (14.5, 12), (13, 13.5), (3, 13.5), (1.5, 12)])],
    'zip': DOCUMENT + ZIPPER,
    'pdf': DOCUMENT,
}


def read_png(path):
    """Returns the width, the height and the rows of (red, green, blue, alpha) tuples of a PNG file."""
    data = open(path, 'rb').read()
    if data[:8] != b'\x89PNG\r\n\x1a\n':
        raise SystemExit(path + ' is not a PNG')
    position, header, parts = 8, None, []
    while position < len(data):
        length, kind = struct.unpack('>I4s', data[position:position + 8])
        body = data[position + 8:position + 8 + length]
        if kind == b'IHDR':
            header = struct.unpack('>IIBBBBB', body)
        elif kind == b'IDAT':
            parts.append(body)
        position += 12 + length
    width, height, depth, colour, _, _, interlace = header
    if depth != 8 or colour not in (2, 6) or interlace:
        raise SystemExit(path + ' is not an 8-bit RGB or RGBA PNG without interlacing')
    channels = 3 if colour == 2 else 4
    stride = width * channels
    raw = zlib.decompress(b''.join(parts))
    rows, previous = [], bytearray(stride)
    for y in range(height):
        start = y * (stride + 1)
        method, line = raw[start], bytearray(raw[start + 1:start + 1 + stride])
        for i in range(stride):
            left = line[i - channels] if i >= channels else 0
            above = previous[i]
            corner = previous[i - channels] if i >= channels else 0
            if method == 1:
                line[i] = (line[i] + left) & 255
            elif method == 2:
                line[i] = (line[i] + above) & 255
            elif method == 3:
                line[i] = (line[i] + (left + above) // 2) & 255
            elif method == 4:
                estimate = left + above - corner
                a, b, c = abs(estimate - left), abs(estimate - above), abs(estimate - corner)
                near = left if a <= b and a <= c else above if b <= c else corner
                line[i] = (line[i] + near) & 255
        rows.append([tuple(line[x * channels:(x + 1) * channels]) + ((255,) if channels == 3 else ()) for x in range(width)])
        previous = line
    return width, height, rows


def premultiplied(rows):
    """Turns rows of (r, g, b, a) into rows of (r, g, b, a) with the colour scaled by the alpha, all in 0 to 1."""
    return [[(r * a / 65025, g * a / 65025, b * a / 65025, a / 255) for r, g, b, a in row] for row in rows]


def shrink(pixels, factor):
    """Averages blocks of factor by factor pixels of a premultiplied picture."""
    size = len(pixels) // factor
    out = []
    for y in range(size):
        row = []
        for x in range(size):
            block = [pixels[y * factor + j][x * factor + i] for j in range(factor) for i in range(factor)]
            row.append(tuple(sum(p[k] for p in block) / len(block) for k in range(4)))
        out.append(row)
    return out


def inside(polygon, x, y):
    """Whether the point is inside the polygon, by counting the edges a ray to the right crosses."""
    crossings = False
    for i, (x1, y1) in enumerate(polygon):
        x2, y2 = polygon[(i + 1) % len(polygon)]
        if (y1 > y) != (y2 > y) and x < (x2 - x1) * (y - y1) / (y2 - y1) + x1:
            crossings = not crossings
    return crossings


def flat_icon(kind, size):
    """Draws the app's flat icon of the kind in size by size premultiplied pixels."""
    shapes = FLAT[kind]
    unit = 16 / size
    out = []
    for py in range(size):
        row = []
        for px in range(size):
            total, covered = [0.0, 0.0, 0.0], 0
            for sy in range(SUPERSAMPLE):
                for sx in range(SUPERSAMPLE):
                    x = (px + (sx + 0.5) / SUPERSAMPLE) * unit
                    y = (py + (sy + 0.5) / SUPERSAMPLE) * unit
                    for colour, polygon in reversed(shapes):
                        if inside(polygon, x, y):
                            for k in range(3):
                                total[k] += ((colour >> (16 - 8 * k)) & 255) / 255
                            covered += 1
                            break
            count = SUPERSAMPLE * SUPERSAMPLE
            row.append((total[0] / count, total[1] / count, total[2] / count, covered / count))
        out.append(row)
    return out


def distance(region, inked, background, icon):
    """The mean colour difference, 0 to 255, over the best placement of the icon inside the region."""
    size = len(icon)
    height, width = len(region), len(region[0])
    shown = [[(r + background[0] * (1 - a), g + background[1] * (1 - a), b + background[2] * (1 - a), a > 0.5)
              for r, g, b, a in row] for row in icon]
    best = 255.0
    for dy in range(height - size + 1):
        for dx in range(width - size + 1):
            total, used = 0.0, 0
            for y in range(size):
                for x in range(size):
                    r, g, b, solid = shown[y][x]
                    if solid or inked[dy + y][dx + x]:
                        seen = region[dy + y][dx + x]
                        total += (abs(seen[0] - r) + abs(seen[1] - g) + abs(seen[2] - b)) / 3 * 255
                        used += 1
            if used and total / used < best:
                best = total / used
    return best


def main():
    """Prints the three distances."""
    region_path, region_points, kind, points, same, *others = sys.argv[1:]
    width, height, rows = read_png(region_path)
    scale = width / float(region_points)
    size = round(int(points) * scale)
    background = tuple(c / 255 for c in rows[height // 2][1][:3])
    region = [[tuple(c / 255 for c in pixel[:3]) for pixel in row] for row in rows]
    inked = [[max(abs(pixel[k] - background[k]) for k in range(3)) * 255 > INK for pixel in row] for row in region]

    def finder(path):
        _, side, picture = read_png(path)
        if side % size:
            raise SystemExit('the display scale %s does not divide the reference icon' % scale)
        return shrink(premultiplied(picture), side // size)

    same_score = distance(region, inked, background, finder(same))
    other_score = min(distance(region, inked, background, finder(path)) for path in others)
    flat_score = distance(region, inked, background, flat_icon(kind, size))
    print('%.1f %.1f %.1f' % (same_score, other_score, flat_score))


if __name__ == '__main__':
    main()
