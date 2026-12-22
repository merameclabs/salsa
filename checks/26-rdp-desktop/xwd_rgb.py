"""Gate 26: reads `xwd -root -silent` on stdin and prints `WIDTH HEIGHT SHA256`, the SHA-256 of
the screen's RGB bytes, rows top to bottom. The same reading as web/tests/e2e/desktop-helpers.ts's
xwdRgb: ZPixmap at 32 bits per pixel, each channel taken by its mask."""

import hashlib
import struct
import sys


def main() -> int:
    data = sys.stdin.buffer.read()
    if len(data) < 100:
        print("xwd: short input", file=sys.stderr)
        return 1
    u32 = struct.unpack(">25I", data[:100])
    header_size, fmt = u32[0], u32[2]
    width, height = u32[4], u32[5]
    byte_order, bits_per_pixel, bytes_per_line = u32[7], u32[11], u32[12]
    masks = u32[14:17]
    ncolors = u32[19]
    if fmt != 2 or bits_per_pixel != 32:
        print(f"xwd: format {fmt}, {bits_per_pixel} bpp", file=sys.stderr)
        return 1
    start = header_size + ncolors * 12
    shifts = [(m & -m).bit_length() - 1 for m in masks]
    pixel = "<I" if byte_order == 0 else ">I"
    rgb = bytearray(width * height * 3)
    o = 0
    for y in range(height):
        row = start + y * bytes_per_line
        for (p,) in struct.iter_unpack(pixel, data[row : row + width * 4]):
            rgb[o] = (p & masks[0]) >> shifts[0]
            rgb[o + 1] = (p & masks[1]) >> shifts[1]
            rgb[o + 2] = (p & masks[2]) >> shifts[2]
            o += 3
    print(width, height, hashlib.sha256(rgb).hexdigest())
    return 0


if __name__ == "__main__":
    sys.exit(main())
