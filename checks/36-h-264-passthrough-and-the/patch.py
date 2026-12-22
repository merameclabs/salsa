"""Gate 36: the mean of each channel over the 16x16 block centred at (argv[3], argv[4]) of a file of
RGB bytes (argv[1], rows top to bottom) whose width is argv[2]. Prints `R G B`, one decimal each.
Exits 1 when the block isn't inside the picture."""

import sys


def main() -> int:
    data = open(sys.argv[1], "rb").read()
    width, cx, cy = int(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4])
    height = len(data) // (width * 3)
    x0, y0 = cx - 8, cy - 8
    if x0 < 0 or y0 < 0 or x0 + 16 > width or y0 + 16 > height:
        print(f"patch: a block at ({x0}, {y0}) outside {width}x{height}", file=sys.stderr)
        return 1
    sums = [0, 0, 0]
    for y in range(y0, y0 + 16):
        row = (y * width + x0) * 3
        for i in range(16 * 3):
            sums[i % 3] += data[row + i]
    print(" ".join(f"{s / 256:.1f}" for s in sums))
    return 0


if __name__ == "__main__":
    sys.exit(main())
