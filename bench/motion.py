#!/usr/bin/env python3
"""The desktops' motion scene (`bench/run scene DESKTOP video`): raw 480 × 360 RGB frames on
stdout, 30 a second, for ffplay to show in a window.

Each frame says when it was made, twice. For a program, its top 40 rows are 20 blocks of 24
pixels, black or white: the wall clock in milliseconds, modulo 65 536, as 16 bits, then 4 bits
of check. Blocks that size survive any lossy coding, so whoever sees the picture can tell which
frame it is and how old (frames.mjs, `readCode`). For a person, a stopwatch in big digits counts
the seconds and hundredths since the scene began (`--zero MS`, a wall clock's time; the first
frame's otherwise), and a block crosses the window once a second and a half: two pictures of
the scene side by side say at a glance which is behind, and which moves in jumps.

Under all of it, bands of colour move diagonally, as a video would.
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


# The stopwatch: a dark panel in the body (rows are the body's, under the strip), with `SS.hh`
# in seven-segment digits. The sweep: a track near the bottom, and a block that crosses it.
PANEL = {"x": 70, "y": 50, "width": 340, "height": 150}
DIGIT = {"width": 60, "height": 110, "stroke": 14, "gap": 14, "point": 16}
SWEEP = {"y": 240, "height": 44, "block": 48, "period_ms": 1500}
DARK, LIGHT, DIM = (18, 22, 30), (250, 250, 245), (40, 46, 58)
# Which of a digit's segments are lit: top, top left, top right, middle, bottom left, bottom
# right, bottom.
SEGMENTS = {"0": "1110111", "1": "0010010", "2": "1011101", "3": "1011011", "4": "0111010",
            "5": "1101011", "6": "1101111", "7": "1010010", "8": "1111111", "9": "1111011"}


def stopwatch_text(ms: float) -> str:
    """`SS.hh` for a time since the scene began: seconds modulo 100, and hundredths."""
    hundredths = max(0, int(ms)) // 10 % 10000
    return f"{hundredths // 100:02d}.{hundredths % 100:02d}"


def glyph(ch: str) -> list[bytes]:
    """A character's rows of RGB, DIGIT's height: a digit, or the point."""
    w, h, s = DIGIT["width"], DIGIT["height"], DIGIT["stroke"]
    if ch == ".":
        w = DIGIT["point"]
        return [b"".join(bytes(LIGHT if y >= h - s and x < s else DARK) for x in range(w)) for y in range(h)]
    top, tl, tr, mid, bl, br, bottom = (c == "1" for c in SEGMENTS[ch])
    half = (h - s) // 2

    def lit(x: int, y: int) -> bool:
        return ((top and y < s) or (mid and half <= y < half + s) or (bottom and y >= h - s)
                or (tl and x < s and y < half + s) or (bl and x < s and y >= half)
                or (tr and x >= w - s and y < half + s) or (br and x >= w - s and y >= half))
    return [b"".join(bytes(LIGHT if lit(x, y) else DARK) for x in range(w)) for y in range(h)]


def panel_rows(glyphs: dict[str, list[bytes]], text: str) -> list[bytes]:
    """The stopwatch's panel showing `text`: PANEL's height of rows, each PANEL's width."""
    gap = bytes(DARK) * DIGIT["gap"]
    wide = sum(len(glyphs[c][0]) // 3 for c in text) + DIGIT["gap"] * (len(text) - 1)
    left = bytes(DARK) * ((PANEL["width"] - wide) // 2)
    right = bytes(DARK) * (PANEL["width"] - wide - len(left) // 3)
    blank = bytes(DARK) * PANEL["width"]
    above = (PANEL["height"] - DIGIT["height"]) // 2
    rows = [blank] * above
    rows += [left + gap.join(glyphs[c][y] for c in text) + right for y in range(DIGIT["height"])]
    return rows + [blank] * (PANEL["height"] - len(rows))


def sweep_row(ms: float) -> bytes:
    """The sweep's track at a time since the scene began: the block as far across as the time
    is through its period."""
    x = int((max(0.0, ms) % SWEEP["period_ms"]) / SWEEP["period_ms"] * (WIDTH - SWEEP["block"]))
    return bytes(DIM) * x + bytes(LIGHT) * SWEEP["block"] + bytes(DIM) * (WIDTH - SWEEP["block"] - x)


def body(rows: list[bytes], k: int, glyphs: dict[str, list[bytes]] | None = None, ms: float = 0) -> bytes:
    """The picture under the strip: the bands, moved on by the frame's number; with `glyphs`,
    the stopwatch and the sweep over them, at `ms` since the scene began."""
    shift = (k * 6 % WIDTH) * 3
    out = [(row := rows[(y + 2 * k) % len(rows)])[shift:] + row[:shift] for y in range(HEIGHT - STRIP)]
    if glyphs is not None:
        a, b = PANEL["x"] * 3, (PANEL["x"] + PANEL["width"]) * 3
        for i, row in enumerate(panel_rows(glyphs, stopwatch_text(ms))):
            y = PANEL["y"] + i
            out[y] = out[y][:a] + row + out[y][b:]
        track = sweep_row(ms)
        for y in range(SWEEP["y"], SWEEP["y"] + SWEEP["height"]):
            out[y] = track
    return b"".join(out)


def main() -> int:
    rows = texture()
    glyphs = {c: glyph(c) for c in "0123456789."}
    out = sys.stdout.buffer
    start = time.time()
    zero = float(sys.argv[sys.argv.index("--zero") + 1]) if "--zero" in sys.argv else start * 1000
    k = 0
    while True:
        due = start + k / FPS
        wait = due - time.time()
        if wait > 0:
            time.sleep(wait)
        elif wait < -0.5:  # stalled: don't run to catch up
            start, k = time.time(), 0
        try:
            now = time.time() * 1000
            out.write(strip(int(now)) + body(rows, k, glyphs, now - zero))
            out.flush()
        except BrokenPipeError:
            return 0
        k += 1


if __name__ == "__main__":
    sys.exit(main())
