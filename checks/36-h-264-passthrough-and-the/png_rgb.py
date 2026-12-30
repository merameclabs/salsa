"""Gate 36: an 8-bit RGB PNG (colour type 2, as `salsa rdp probe` writes desktop.png), or one with a
palette (colour type 3, 1 to 8 bits a pixel, as `salsa frame` sends a picture of few colours), not
interlaced, as raw RGB bytes, rows top to bottom, in the file argv[2]. Prints `WIDTH HEIGHT`. Exits 1
for any other PNG."""

import struct
import sys
import zlib


def paeth(a: int, b: int, c: int) -> int:
    p = a + b - c
    pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
    if pa <= pb and pa <= pc:
        return a
    return b if pb <= pc else c


def main() -> int:
    data = open(sys.argv[1], "rb").read()
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        print("png_rgb: not a PNG", file=sys.stderr)
        return 1
    pos, idat, header, palette = 8, b"", None, b""
    while pos + 8 <= len(data):
        length, kind = struct.unpack(">I4s", data[pos : pos + 8])
        body = data[pos + 8 : pos + 8 + length]
        pos += 12 + length
        if kind == b"IHDR":
            header = struct.unpack(">IIBBBBB", body)
        elif kind == b"PLTE":
            palette = body
        elif kind == b"IDAT":
            idat += body
        elif kind == b"IEND":
            break
    if header is None:
        print("png_rgb: no IHDR", file=sys.stderr)
        return 1
    width, height, depth, colour, _, _, interlace = header
    if (depth, colour) not in [(8, 2), (1, 3), (2, 3), (4, 3), (8, 3)] or interlace != 0:
        print(f"png_rgb: depth {depth}, colour type {colour}, interlace {interlace}", file=sys.stderr)
        return 1
    raw = zlib.decompress(idat)
    # Bytes to a row, and from a byte to the one before it that its filter reads.
    stride, step = (width * 3, 3) if colour == 2 else ((width * depth + 7) // 8, 1)
    if len(raw) != (stride + 1) * height:
        print(f"png_rgb: {len(raw)} bytes of scanlines for {width}x{height}", file=sys.stderr)
        return 1
    out = bytearray(stride * height)
    prev = bytearray(stride)
    for y in range(height):
        kind = raw[y * (stride + 1)]
        line = bytearray(raw[y * (stride + 1) + 1 : (y + 1) * (stride + 1)])
        for x in range(stride):
            left = line[x - step] if x >= step else 0
            up = prev[x]
            ul = prev[x - step] if x >= step else 0
            if kind == 1:
                line[x] = (line[x] + left) & 0xFF
            elif kind == 2:
                line[x] = (line[x] + up) & 0xFF
            elif kind == 3:
                line[x] = (line[x] + (left + up) // 2) & 0xFF
            elif kind == 4:
                line[x] = (line[x] + paeth(left, up, ul)) & 0xFF
            elif kind != 0:
                print(f"png_rgb: filter type {kind}", file=sys.stderr)
                return 1
        out[y * stride : (y + 1) * stride] = line
        prev = line
    if colour == 3:
        rows, out = out, bytearray()
        for y in range(height):
            for x in range(width):
                byte = rows[y * stride + x * depth // 8]
                at = 3 * (byte >> (8 - depth - x * depth % 8) & ((1 << depth) - 1))
                if at + 3 > len(palette):
                    print(f"png_rgb: colour {at // 3} isn't in the palette", file=sys.stderr)
                    return 1
                out += palette[at : at + 3]
    with open(sys.argv[2], "wb") as f:
        f.write(out)
    print(width, height)
    return 0


if __name__ == "__main__":
    sys.exit(main())
