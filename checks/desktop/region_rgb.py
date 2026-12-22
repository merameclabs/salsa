"""The SHA-256 of a screen region's RGB bytes (rows top to bottom), from a PNG (desk.py's reading,
gate 30) or from `xwd -root -silent` on stdin (gate 26's xwd_rgb.py's reading), for comparing an
agent's observation with the X screen away from the pointer, which xwd leaves out.

    python3 -I region_rgb.py X Y WIDTH HEIGHT FILE.png
    xwd -root -silent | python3 -I region_rgb.py X Y WIDTH HEIGHT -
"""

import hashlib
import importlib.util
import pathlib
import struct
import sys

REPO = pathlib.Path(__file__).resolve().parents[2]


def png_rows(path: str) -> tuple[int, int, list[bytes]]:
    spec = importlib.util.spec_from_file_location(
        "desk", REPO / "checks/30-agent-desktops-observe-and-act/desk.py"
    )
    assert spec is not None and spec.loader is not None
    desk = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(desk)
    return desk.png_rgb(pathlib.Path(path).read_bytes())


def xwd_rows(data: bytes) -> tuple[int, int, list[bytes]]:
    if len(data) < 100:
        raise SystemExit("xwd: short input")
    u32 = struct.unpack(">25I", data[:100])
    header_size, fmt, width, height = u32[0], u32[2], u32[4], u32[5]
    byte_order, bits_per_pixel, bytes_per_line = u32[7], u32[11], u32[12]
    masks, ncolors = u32[14:17], u32[19]
    if fmt != 2 or bits_per_pixel != 32:
        raise SystemExit(f"xwd: format {fmt}, {bits_per_pixel} bpp")
    start = header_size + ncolors * 12
    shifts = [(m & -m).bit_length() - 1 for m in masks]
    pixel = "<I" if byte_order == 0 else ">I"
    rows = []
    for y in range(height):
        row = start + y * bytes_per_line
        line = bytearray()
        for (p,) in struct.iter_unpack(pixel, data[row : row + width * 4]):
            line += bytes(((p & m) >> s) for m, s in zip(masks, shifts))
        rows.append(bytes(line))
    return width, height, rows


def main() -> int:
    x, y, w, h = (int(a) for a in sys.argv[1:5])
    source = sys.argv[5]
    width, height, rows = xwd_rows(sys.stdin.buffer.read()) if source == "-" else png_rows(source)
    if x + w > width or y + h > height:
        print(f"region_rgb: {x},{y} {w}x{h} is past the {width}x{height} screen", file=sys.stderr)
        return 1
    digest = hashlib.sha256()
    for row in rows[y : y + h]:
        digest.update(bytes(row[x * 3 : (x + w) * 3]))
    print(digest.hexdigest())
    return 0


if __name__ == "__main__":
    sys.exit(main())
