#!/usr/bin/env python3
"""The desktops' motion scene (`bench/run scene DESKTOP video`): raw 480 × 360 RGB frames on
stdout, 30 a second, for ffplay to show in a window.

Each frame says when it was made. Its top 40 rows are 20 blocks of 24 pixels, black or white:
the wall clock in milliseconds, modulo 65 536, as 16 bits, then 4 bits of check. Blocks that
size survive any lossy coding, so whoever sees the picture can tell which frame it is and how
old (frames.mjs, `readCode`). Under the strip, bands of colour move diagonally, as a video would.
"""
from __future__ import annotations

import sys
import time

WIDTH, HEIGHT, STRIP, BLOCK = 480, 360, 40, 24
FPS = 30
BITS = 20


def code_bits(ms: int) -> list[int]:
    """The strip's 20 bits for a time in ms: its low 16 bits, most significant first, then the
    sum of its four nibbles and 5, modulo 16 (the 5, so that a black screen and a white one are
    no frame's strip)."""
    v = ms & 0xFFFF
    check = ((v >> 12) + (v >> 8) + (v >> 4) + v + 5) & 0xF
    return [(v >> (15 - i)) & 1 for i in range(16)] + [(check >> (3 - i)) & 1 for i in range(4)]


def strip(ms: int) -> bytes:
    white, black = b"\xff" * (3 * BLOCK), b"\x00" * (3 * BLOCK)
    return b"".join(white if b else black for b in code_bits(ms)) * STRIP


def read_code(rgb: bytes, width: int, x0: int, y0: int) -> int | None:
    """The time a frame says it was made, read from RGB bytes of a screen on which the scene's
    window is at (x0, y0); None when the strip isn't there or its check fails."""
    bits = []
    y = y0 + STRIP // 2
    for i in range(BITS):
        p = (y * width + x0 + i * BLOCK + BLOCK // 2) * 3
        if p < 0 or p + 3 > len(rgb):
            return None
        mean = sum(rgb[p:p + 3]) / 3
        if 80 < mean < 175:
            return None
        bits.append(1 if mean >= 175 else 0)
    value = int("".join(map(str, bits[:16])), 2)
    return value if code_bits(value) == bits else None


def age(now_ms: float, code: int) -> int:
    """How old the frame of `code` is at `now_ms`, between -5 s and 60 s."""
    d = (int(now_ms) - code) % 65536
    return d - 65536 if d > 60536 else d


def texture() -> list[bytes]:
    """64 rows of colour bands with a slope in each, which the frames shift and rotate."""
    palette = [(220, 60, 50), (240, 170, 40), (60, 160, 90), (40, 120, 200), (130, 80, 180), (230, 230, 220), (30, 40, 60), (90, 200, 210)]
    rows = []
    for r in range(64):
        row = bytearray()
        for x in range(WIDTH):
            red, green, blue = palette[((x + r * 5) // 40) % len(palette)]
            shade = ((x + r * 5) % 40) * 2 + (r % 8) * 3
            row += bytes((max(0, red - shade), max(0, green - shade), max(0, blue - shade)))
        rows.append(bytes(row))
    return rows


def body(rows: list[bytes], k: int) -> bytes:
    shift = (k * 6 % WIDTH) * 3
    return b"".join((row := rows[(y + 2 * k) % len(rows)])[shift:] + row[:shift] for y in range(HEIGHT - STRIP))


def main() -> int:
    rows = texture()
    out = sys.stdout.buffer
    start = time.time()
    k = 0
    while True:
        due = start + k / FPS
        wait = due - time.time()
        if wait > 0:
            time.sleep(wait)
        elif wait < -0.5:  # stalled: don't run to catch up
            start, k = time.time(), 0
        try:
            out.write(strip(int(time.time() * 1000)) + body(rows, k))
            out.flush()
        except BrokenPipeError:
            return 0
        k += 1


if __name__ == "__main__":
    sys.exit(main())
