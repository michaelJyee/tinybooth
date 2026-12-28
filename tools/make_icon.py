"""Draw the Tinybooth app icon (a red "record" dot on a dark rounded square)
as a PNG using only the Python standard library.

    python3 tools/make_icon.py app/icons/icon.png
"""
import struct
import sys
import zlib

SIZE = 1024
SS = 2  # supersampling for smooth edges


def inside_rounded_square(x, y, margin, radius):
    lo, hi = margin, SIZE - margin
    if x < lo or x > hi or y < lo or y > hi:
        return False
    cx = min(max(x, lo + radius), hi - radius)
    cy = min(max(y, lo + radius), hi - radius)
    return (x - cx) ** 2 + (y - cy) ** 2 <= radius ** 2


def pixel(px, py):
    bg = ring = dot = 0
    for sy in range(SS):
        for sx in range(SS):
            x = px + (sx + 0.5) / SS
            y = py + (sy + 0.5) / SS
            if inside_rounded_square(x, y, 100, 185):
                bg += 1
                d2 = (x - SIZE / 2) ** 2 + (y - SIZE / 2) ** 2
                if d2 <= 205 ** 2:
                    dot += 1
                elif 245 ** 2 <= d2 <= 275 ** 2:
                    ring += 1
    n = SS * SS
    if bg == 0:
        return (0, 0, 0, 0)
    # Blend: background #1c1c1f, ring #3a3a40, dot #ff3b30.
    r = (0x1C * (bg - ring - dot) + 0x3A * ring + 0xFF * dot) / bg
    g = (0x1C * (bg - ring - dot) + 0x3A * ring + 0x3B * dot) / bg
    b = (0x1F * (bg - ring - dot) + 0x40 * ring + 0x30 * dot) / bg
    return (int(r), int(g), int(b), int(255 * bg / n))


def png(path):
    rows = []
    for y in range(SIZE):
        row = bytearray([0])
        for x in range(SIZE):
            row.extend(pixel(x, y))
        rows.append(bytes(row))
    raw = b"".join(rows)

    def chunk(kind, data):
        c = struct.pack(">I", len(data)) + kind + data
        return c + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    ihdr = struct.pack(">IIBBBBB", SIZE, SIZE, 8, 6, 0, 0, 0)
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n")
        f.write(chunk(b"IHDR", ihdr))
        f.write(chunk(b"IDAT", zlib.compress(raw, 9)))
        f.write(chunk(b"IEND", b""))


if __name__ == "__main__":
    png(sys.argv[1] if len(sys.argv) > 1 else "icon.png")
