"""The side-by-side videos' pure half: which picture shows when, the words burned into the
header, and ffmpeg's arguments. bench/run records the pictures (video.mjs) and runs ffmpeg;
test_compose.py tests these.

Timing is the recording's own: every picture is shown from the moment the page drew it until
the next one, so a stall is as long in the video as it was in the page. Nothing is sped up and
nothing is dropped.
"""
from __future__ import annotations

FPS = 30
# Each product's half of the video, and the header above both.
HALF = (640, 400)
HEADER = 56
# The inline animation: narrower, fewer frames a second, and under this size.
INLINE_WIDTH = 900
INLINE_BYTES = 4_000_000
# Tried in order until the animation is small enough: (frames a second, libwebp's quality).
INLINE_TRIES = [(8, 55), (8, 40), (6, 40), (6, 28), (5, 20), (4, 12)]
# The contact sheet's instants, in seconds from the click, for a desktop and for a terminal.
SHEET = {"desktop": [1.0, 8.5, 11.5, 15.5, 20.5, 25.2], "terminal": [1.0, 6.5, 9.0, 12.5]}


def frame_list(frames: list[dict], start: float, end: float) -> list[tuple[str, float]]:
    """What is shown from `start` to `end` (ms, the recording's clock): each picture's file and
    how long it stays, in seconds. The first is whatever was on the page at `start`."""
    frames = sorted(frames, key=lambda f: f["t"])
    if not frames:
        raise ValueError("no pictures were recorded")
    before = [f for f in frames if f["t"] <= start]
    shown = before[-1:] + [f for f in frames if start < f["t"] < end] or frames[:1]
    out = []
    for i, f in enumerate(shown):
        t0 = f["t"] if i else start
        t1 = shown[i + 1]["t"] if i + 1 < len(shown) else end
        out.append((f["file"], max(0.001, (t1 - t0) / 1000)))
    return out


def concat_text(entries: list[tuple[str, float]]) -> str:
    """ffmpeg's concat list for `frame_list`'s entries. The last file is named twice: the
    demuxer shows a last picture for no time otherwise."""
    lines = ["ffconcat version 1.0"]
    for name, seconds in entries:
        lines += [f"file '{name}'", f"duration {seconds:.4f}"]
    lines.append(f"file '{entries[-1][0]}'")
    return "\n".join(lines) + "\n"


def profile_words(profile: dict) -> str:
    """A profile as the header says it: `150 ms round trip, 20 ms jitter, 1 % loss, 5 / 1 Mbit/s`."""
    def mbit(kbit: float) -> str:
        return f"{kbit / 1000:g}"
    parts = []
    if profile.get("rtt_ms"):
        parts.append(f"{profile['rtt_ms']:g} ms round trip")
    if profile.get("jitter_ms"):
        parts.append(f"{profile['jitter_ms']:g} ms jitter")
    if profile.get("loss_pct"):
        parts.append(f"{profile['loss_pct']:g} % loss")
    if profile.get("down_kbit") or profile.get("up_kbit"):
        parts.append(f"{mbit(profile.get('down_kbit', 0))} / {mbit(profile.get('up_kbit', 0))} Mbit/s")
    return ", ".join(parts) or "no shaping"


def header_texts(protocol: str, profile: dict, salsa: str, guacamole: str) -> dict[str, str]:
    return {"left": salsa, "right": guacamole, "under": f"{protocol.upper()} on {profile['name']}: {profile_words(profile)}"}


def video_args(lists: tuple[str, str], crops: tuple[dict, dict], texts: dict[str, str], lead: float, seconds: float, out: str) -> list[str]:
    """ffmpeg's arguments (after `ffmpeg`) for the side-by-side video: both recordings at their
    own timing, each cut to its session's box, Salsa on the left, the header above, a clock that
    is at zero at the click. VP9 in WebM. `texts` names the files that hold the header's words."""
    w, h = HALF
    halves = []
    for i, crop in enumerate(crops):
        halves.append(f"[{i}:v]fps={FPS},crop={crop['width']}:{crop['height']}:{crop['x']}:{crop['y']},scale={w}:{h}:flags=lanczos,setsar=1[v{i}]")
    grey, white = "0xb0b6c0", "white"
    draw = [
        # The words as they are: a `%` in them (a profile's loss) is no expansion.
        f"drawtext=textfile={texts['left']}:expansion=none:x=16:y=9:fontsize=20:fontcolor={white}",
        f"drawtext=textfile={texts['right']}:expansion=none:x={w + 16}:y=9:fontsize=20:fontcolor={white}",
        f"drawtext=textfile={texts['under']}:expansion=none:x=16:y=35:fontsize=14:fontcolor={grey}",
        f"drawtext=text='%{{pts\\:hms\\:{-lead:g}}}':x=w-tw-16:y=35:fontsize=14:fontcolor={grey}",
    ]
    graph = ";".join(halves) + f";[v0][v1]hstack=inputs=2,pad={2 * w}:{h + HEADER}:0:{HEADER}:color=0x16181d," + ",".join(draw) + "[v]"
    return ["-hide_banner", "-loglevel", "error", "-y",
            "-f", "concat", "-safe", "0", "-i", lists[0], "-f", "concat", "-safe", "0", "-i", lists[1],
            "-filter_complex", graph, "-map", "[v]", "-t", f"{seconds:g}", "-r", str(FPS),
            "-c:v", "libvpx-vp9", "-crf", "36", "-b:v", "0", "-row-mt", "1", "-cpu-used", "4", "-pix_fmt", "yuv420p", "-an", out]


def inline_args(video: str, fps: int, quality: int, out: str) -> list[str]:
    """The inline animation from the video: an animated WebP that plays once through and again."""
    return ["-hide_banner", "-loglevel", "error", "-y", "-i", video,
            "-vf", f"fps={fps},scale={INLINE_WIDTH}:-2:flags=lanczos", "-c:v", "libwebp_anim", "-lossless", "0",
            "-q:v", str(quality), "-compression_level", "4", "-loop", "0", "-an", out]


def sheet_args(video: str, instants: list[float], lead: float, out: str) -> list[str]:
    """The contact sheet: the video's picture at each instant (seconds from the click), one
    under the other."""
    args = ["-hide_banner", "-loglevel", "error", "-y"]
    for t in instants:
        args += ["-ss", f"{t + lead:g}", "-i", video]
    stack = "".join(f"[{i}:v]" for i in range(len(instants))) + f"vstack=inputs={len(instants)}[v]"
    return [*args, "-filter_complex", stack, "-map", "[v]", "-frames:v", "1", "-update", "1", out]


def media_names(protocol: str, profile: str) -> dict[str, str]:
    stem = f"{protocol}-{profile}"
    return {"video": f"{stem}.webm", "inline": f"{stem}.webp", "sheet": f"{stem}-sheet.png"}
