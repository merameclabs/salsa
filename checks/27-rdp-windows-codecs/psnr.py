"""Gate 27: prints the PSNR, in dB with two decimals, between two files of RGB bytes of the same
size (99.00 when they are equal). It exits 1 when the sizes differ or a file is empty."""

import math
import sys


def main() -> int:
    with open(sys.argv[1], "rb") as f:
        a = f.read()
    with open(sys.argv[2], "rb") as f:
        b = f.read()
    if len(a) != len(b) or not a:
        print(f"psnr: {len(a)} and {len(b)} bytes", file=sys.stderr)
        return 1
    # Squared differences from a table: most bytes are equal, and the rest take one lookup.
    squares = [d * d for d in range(256)]
    total = 0
    for x, y in zip(a, b):
        if x != y:
            total += squares[abs(x - y)]
    if total == 0:
        print("99.00")
        return 0
    mse = total / len(a)
    print(f"{10 * math.log10(255 * 255 / mse):.2f}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
