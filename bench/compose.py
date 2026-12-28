"""The side-by-side videos' pure half: which picture shows when, what each clip's own pictures
say (the words under each product), the header's words, and ffmpeg's arguments. bench/run
records the pictures (video.mjs) and runs ffmpeg; test_compose.py tests these.

Timing is the recording's own: every picture is shown from the moment the page drew it until
the next one, so a stall is as long in the video as it was in the page. Nothing is sped up and
nothing is dropped. The two recordings are aligned at the clip's zero: the click that opens a
connection, the first key, or the moment the motion scene's stopwatch started.
"""
from __future__ import annotations

import re
import statistics

FPS = 30
# Each product's half of the video is this wide; the header above both, the captions under them.
HALF_WIDTH = 640
HEADER = 64
FOOTER = 48
# The inline animation: narrower, fewer frames a second, and under this size.
INLINE_WIDTH = 900
INLINE_BYTES = 4_000_000
# Tried in order until the animation is small enough: (frames a second, libwebp's quality).
# The first tries keep enough frames a second for a product's own to be told apart.
INLINE_TRIES = [(20, 60), (20, 45), (15, 45), (15, 32), (12, 30), (10, 24), (8, 16)]
# What each clip shows, as the header says it; the plans say which are recorded.
CLIPS = {"motion": "Video in a window", "typing": "Typing", "open": "Opening a connection"}
# The clips `bench/run video` records: (clip, protocol, profiles). `MORE` is `--more`'s.
PLAN = [("motion", "vnc", ("lan", "broadband", "transcontinental", "lossy-wifi", "mobile", "constrained")),
        ("typing", "ssh", ("transcontinental", "mobile", "constrained")),
        ("open", "rdp", ("broadband", "mobile"))]
MORE = [("motion", "rdp", ("lossy-wifi", "mobile", "constrained")), ("typing", "ssh", ("lan",)), ("open", "vnc", ("broadband", "mobile")),
        ("open", "ssh", ("broadband", "mobile"))]
# The contact sheet's instants, in seconds from the clip's zero.
SHEET = {"motion": [3.0, 7.0, 11.0], "typing": [1.5, 3.5, 6.5], "open": [0.3, 1.0, 2.0, 4.5]}
# How often the words under a product are worked out again, and over how long a product's
# frames are counted (ms).
CAPTION_MS = 500
FPS_WINDOW_MS = 1000
# A caption is drawn as it is written: only these characters, none of which ffmpeg's filter
# graph or its drawtext reads as its own.
SAFE = re.compile(r"[A-Za-z0-9 .·/()+-]*\Z")


def takes(profiles: list[str], protocols: list[str] | None = None, clips: list[str] | None = None, more: bool = False) -> list[tuple[str, str, str]]:
    """The clips to record, (clip, protocol, profile), of the plan's (and `--more`'s) that are on
    the profiles named, and of the protocols and clips named when any are."""
    out = []
    for clip, protocol, on in PLAN + (MORE if more else []):
        for profile in on:
            if profile in profiles and (not protocols or protocol in protocols) and (not clips or clip in clips):
                out.append((clip, protocol, profile))
    return out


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


def header_texts(clip: str, protocol: str, profile: dict, salsa: str, guacamole: str) -> dict[str, str]:
    return {"left": salsa, "right": guacamole,
            "under": f"{CLIPS[clip]}, {protocol.upper()}, on the {profile['name']} link: {profile_words(profile)}"}


# --- What a clip's own pictures say ------------------------------------------------------------------

def seconds_words(ms: float) -> str:
    """A time a person reads at a glance: `8 ms`, `270 ms` (to the nearest ten from a hundred
    up, so that it doesn't flicker), `6.3 s`."""
    if ms < 100:
        return f"{round(ms)} ms"
    return f"{round(ms / 10) * 10} ms" if ms < 995 else f"{ms / 1000:.1f} s"


def motion_at(readings: list[dict], now: float) -> dict | None:
    """What a page showed of the motion scene at `now` (ms): `fps`, the distinct frames of the
    scene it showed in the second before, and `behind_ms`, how old the scene's frame on the page
    was then. `readings` are {t, code, age} in time order: each picture's time, the time code of
    the scene's frame in it and that frame's age when the picture was drawn (null where the
    picture shows no frame of the scene). None before the page has shown any."""
    seen = [r for r in readings if r["code"] is not None and r["t"] <= now]
    if not seen:
        return None
    last = seen[-1]
    recent = [r for r in seen if r["t"] > now - FPS_WINDOW_MS]
    codes = {r["code"] for r in recent}
    # A frame that was on the page as the second began is not one it showed during it.
    earlier = [r for r in seen if r["t"] <= now - FPS_WINDOW_MS]
    if earlier:
        codes.discard(earlier[-1]["code"])
    return {"fps": len(codes) * 1000 / FPS_WINDOW_MS, "behind_ms": now - last["t"] + last["age"]}


def captions(take: dict) -> list[dict]:
    """The words under a product, from its own recording: {from, to, text} in seconds from the
    video's start; a `timer` instead of `text` is a stopwatch that runs from the clip's zero."""
    lead, end = take["lead_ms"], take["end_ms"]
    zero = take["zero"]
    out: list[dict] = []

    def say(a_ms: float, b_ms: float, text: str) -> None:
        if out and out[-1].get("text") == text and abs(out[-1]["to"] - (lead + a_ms) / 1000) < 1e-6:
            out[-1]["to"] = (lead + b_ms) / 1000
        elif text:
            out.append({"from": (lead + a_ms) / 1000, "to": (lead + b_ms) / 1000, "text": text})

    if take["clip"] == "open":
        first = take.get("first_ms")
        if first is None or first > end:
            out.append({"from": lead / 1000, "to": (lead + end) / 1000, "timer": True})
        else:
            out.append({"from": lead / 1000, "to": (lead + first) / 1000, "timer": True})
            say(first, end, f"first picture after {seconds_words(first)}")
    elif take["clip"] == "motion":
        for a in range(0, int(end), CAPTION_MS):
            b = min(a + CAPTION_MS, end)
            m = motion_at(take.get("readings", []), zero + b)
            say(a, b, "waiting for the video" if m is None else f"{m['fps']:.0f} frame{'' if round(m['fps']) == 1 else 's'} a second · {seconds_words(m['behind_ms'])} behind")
    elif take["clip"] == "typing":
        keys = take.get("keys", [])
        for a in range(0, int(end), CAPTION_MS):
            b = min(a + CAPTION_MS, end)
            shown = [k["ms"] for k in keys if k["ms"] is not None and k["t"] + k["ms"] <= zero + b]
            sent = sum(k["t"] <= zero + b for k in keys)
            if sent:
                say(a, b, f"key to screen {seconds_words(statistics.median(shown))}" if shown else "no key on screen yet")
    return out


def said(take: dict) -> dict:
    """A take's numbers over the whole clip, for the videos' index: what its captions say,
    summed up."""
    if take["clip"] == "open":
        return {"first_picture_ms": take.get("first_ms")}
    if take["clip"] == "typing":
        shown = [k["ms"] for k in take.get("keys", []) if k["ms"] is not None]
        return {"key_ms": statistics.median(shown) if shown else None, "keys_shown": len(shown), "keys": len(take.get("keys", []))}
    # The motion scene's first two seconds are its window opening and each product's start on it.
    at = [motion_at(take.get("readings", []), take["zero"] + ms) for ms in range(2000, int(take["end_ms"]) + 1, CAPTION_MS)]
    at = [m for m in at if m is not None]
    return {"fps": statistics.median(m["fps"] for m in at) if at else None,
            "behind_ms": statistics.median(m["behind_ms"] for m in at) if at else None}


# --- ffmpeg ----------------------------------------------------------------------------------------------

def half_height(crop: dict) -> int:
    """A half's height for a crop of the page: the crop at HALF_WIDTH wide, an even number of rows."""
    return max(2, round(HALF_WIDTH * crop["height"] / crop["width"] / 2) * 2)


def stopwatch(since: float) -> str:
    """drawtext's text for a stopwatch `SS.hh` that is at zero `since` seconds into the video,
    as the motion scene's own (motion.py, `stopwatch_text`)."""
    t = f"max(0\\,t-{since:g})"
    return f"%{{eif\\:mod(floor({t})\\,100)\\:d\\:2}}.%{{eif\\:mod(floor({t}*100)\\,100)\\:d\\:2}}"


def timer(since: float) -> str:
    """drawtext's text for a running `S.t s` from `since` seconds into the video."""
    t = f"max(0\\,t-{since:g})"
    return f"%{{eif\\:floor({t})\\:d}}.%{{eif\\:mod(floor({t}*10)\\,10)\\:d}} s"


def video_args(lists: tuple[str, str], crops: tuple[dict, dict], texts: dict[str, str], said: tuple[list[dict], list[dict]],
               lead: float, seconds: float, out: str, clock: bool = False) -> list[str]:
    """ffmpeg's arguments (after `ffmpeg`) for the side-by-side video: both recordings at their
    own timing, each cut to the same part of its session's box, Salsa on the left; the header
    above (`texts` names the files that hold its words; with `clock`, the motion scene's own
    stopwatch as it stands on the target); and under each product what its recording says
    (`said`: each side's captions). VP9 in WebM."""
    w, h = HALF_WIDTH, half_height(crops[0])
    halves = []
    for i, crop in enumerate(crops):
        halves.append(f"[{i}:v]fps={FPS},crop={crop['width']}:{crop['height']}:{crop['x']}:{crop['y']},scale={w}:{h}:flags=lanczos,setsar=1[v{i}]")
    grey, white, line = "0xb0b6c0", "white", "0x2a2e37"
    draw = [
        # The words as they are: a `%` in them (a profile's loss) is no expansion.
        f"drawtext=textfile={texts['left']}:expansion=none:x=16:y=10:fontsize=22:fontcolor={white}",
        f"drawtext=textfile={texts['right']}:expansion=none:x={w + 16}:y=10:fontsize=22:fontcolor={white}",
        f"drawtext=textfile={texts['under']}:expansion=none:x=16:y=40:fontsize=14:fontcolor={grey}",
        # A line between the two halves.
        f"drawbox=x={w - 1}:y={HEADER}:w=2:h={h + FOOTER}:color={line}:t=fill",
    ]
    if clock:
        draw.append(f"drawtext=text='on the desktop itself  {stopwatch(lead)}':x=w-tw-16:y=40:fontsize=14:fontcolor={grey}:enable='gte(t,{lead:g})'")
    for side, lines in enumerate(said):
        for c in lines:
            text = timer(lead) if c.get("timer") else c["text"]
            if not c.get("timer") and not SAFE.match(text):
                raise ValueError(f"a caption ffmpeg would read as its own: {text!r}")
            draw.append(f"drawtext=text='{text}':x={side * w + 16}:y={HEADER + h + 12}:fontsize=24:fontcolor={white}"
                        f":enable='between(t,{c['from']:.3f},{c['to'] - 0.001:.3f})'")
    graph = ";".join(halves) + f";[v0][v1]hstack=inputs=2,pad={2 * w}:{HEADER + h + FOOTER}:0:{HEADER}:color=0x16181d," + ",".join(draw) + "[v]"
    return ["-hide_banner", "-loglevel", "error", "-y",
            "-f", "concat", "-safe", "0", "-i", lists[0], "-f", "concat", "-safe", "0", "-i", lists[1],
            "-filter_complex", graph, "-map", "[v]", "-t", f"{seconds:g}", "-r", str(FPS),
            "-c:v", "libvpx-vp9", "-crf", "34", "-b:v", "0", "-row-mt", "1", "-cpu-used", "4", "-pix_fmt", "yuv420p", "-an", out]


def inline_args(video: str, fps: int, quality: int, out: str) -> list[str]:
    """The inline animation from the video: an animated WebP that plays once through and again."""
    return ["-hide_banner", "-loglevel", "error", "-y", "-i", video,
            "-vf", f"fps={fps},scale={INLINE_WIDTH}:-2:flags=lanczos", "-c:v", "libwebp_anim", "-lossless", "0",
            "-q:v", str(quality), "-compression_level", "4", "-loop", "0", "-an", out]


def sheet_args(video: str, instants: list[float], lead: float, out: str) -> list[str]:
    """The contact sheet: the video's picture at each instant (seconds from the clip's zero),
    one under the other."""
    args = ["-hide_banner", "-loglevel", "error", "-y"]
    for t in instants:
        args += ["-ss", f"{t + lead:g}", "-i", video]
    stack = "".join(f"[{i}:v]" for i in range(len(instants))) + f"vstack=inputs={len(instants)}[v]"
    return [*args, "-filter_complex", stack, "-map", "[v]", "-frames:v", "1", "-update", "1", out]


def media_names(clip: str, protocol: str, profile: str) -> dict[str, str]:
    stem = f"{clip}-{protocol}-{profile}"
    return {"video": f"{stem}.webm", "inline": f"{stem}.webp", "sheet": f"{stem}-sheet.png"}
