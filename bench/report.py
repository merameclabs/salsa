#!/usr/bin/env python3
"""The benchmark's results as tables: the statistics, the rule that says who leads, and the text
that goes between the markers in README.md and docs/reports/bench.md.

    report.py render [RESULTS]            prints the docs page's block
    report.py write  [RESULTS]            rewrites the block in docs/reports/bench.md and in README.md
    report.py check  [RESULTS]            both blocks are what the results file renders (the check bench.report)

RESULTS is bench/results/latest.json unless named. Nothing here measures anything: `bench/run
measure` writes the results, and test_report.py holds this file's arithmetic and text. Run with
`python3 -I`.
"""
from __future__ import annotations

import json
import math
import statistics
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
RESULTS = HERE / "results" / "latest.json"
README = ROOT / "README.md"
PAGE = ROOT / "docs/reports/bench.md"
BEGIN, END = "<!-- bench:begin -->", "<!-- bench:end -->"
SCHEMA = 1
PRODUCTS = {"salsa": "Salsa", "guacamole": "Guacamole"}
PROTOCOLS = {"ssh": "SSH", "vnc": "VNC", "rdp": "RDP", "all": "–"}
# Where the videos are: a branch the benchmark's workflow writes, which holds nothing else.
MEDIA = "https://github.com/merameclabs/salsa/raw/bench-media"
# The clips README.md shows, (clip, protocol, profile), the first above its table; and each
# clip's words. The docs page shows every clip of the videos' plan (compose.py).
README_VIDEOS = (("motion", "vnc", "mobile"), ("typing", "ssh", "mobile"), ("open", "rdp", "broadband"))
CLIP_WORDS = {
    "motion": "A video playing in a window of a {protocol} desktop",
    "typing": "A line typed in an {protocol} terminal",
    "open": "An {protocol} connection opened from the home page",
}
# The profiles as a person would name them.
PROFILE_WORDS = {
    "lan": "a LAN", "broadband": "home broadband (50 Mbit/s, 20 ms)", "transcontinental": "across a continent (120 ms)",
    "lossy-wifi": "lossy Wi-Fi (2 % loss)", "mobile": "a phone's hotspot (5 Mbit/s, 150 ms, 1 % loss)",
    "constrained": "a 1 Mbit/s link (250 ms)",
}
# A lead needs the medians more than this far apart, or spreads that don't overlap.
LEVEL_WITHIN = 0.05
# The spreads of fewer samples than this say nothing.
SPREAD_SAMPLES = 3

# Every indicator, in the order the tables have them: its words, its unit, which way is better,
# and the profile the summary shows it on when it was measured there (else the first it has).
INDICATORS: dict[str, dict] = {
    "first_picture.warm": {"label": "First picture, web client cached", "unit": "ms", "better": "lower", "headline": "broadband"},
    "first_picture.cold": {"label": "First picture, empty cache", "unit": "ms", "better": "lower", "headline": "mobile"},
    "cold.transfer_kb": {"label": "Bytes to a first picture, empty cache", "unit": "kB", "better": "lower", "headline": "lan"},
    "cold.requests": {"label": "Requests to a first picture, empty cache", "unit": "", "better": "lower", "headline": "lan"},
    "client.code_transfer_kb": {"label": "Web client's code as sent (JS, WASM, CSS)", "unit": "kB", "better": "lower", "headline": "lan"},
    "client.code_uncompressed_kb": {"label": "Web client's code, uncompressed", "unit": "kB", "better": "lower", "headline": "lan"},
    "input.latency": {"label": "Key to picture", "unit": "ms", "better": "lower", "headline": "broadband"},
    "bandwidth.idle.down": {"label": "Bandwidth down, idle", "unit": "kbit/s", "better": "lower", "headline": "broadband"},
    "bandwidth.idle.up": {"label": "Bandwidth up, idle", "unit": "kbit/s", "better": "lower", "headline": "broadband"},
    "bandwidth.typing.down": {"label": "Bandwidth down, typing", "unit": "kbit/s", "better": "lower", "headline": "broadband"},
    "bandwidth.typing.up": {"label": "Bandwidth up, typing", "unit": "kbit/s", "better": "lower", "headline": "broadband"},
    "bandwidth.scroll.down": {"label": "Bandwidth down, scrolling text", "unit": "kbit/s", "better": "lower", "headline": "broadband"},
    "bandwidth.scroll.up": {"label": "Bandwidth up, scrolling text", "unit": "kbit/s", "better": "lower", "headline": "broadband"},
    "bandwidth.drag.down": {"label": "Bandwidth down, a window dragged", "unit": "kbit/s", "better": "lower", "headline": "broadband"},
    "bandwidth.drag.up": {"label": "Bandwidth up, a window dragged", "unit": "kbit/s", "better": "lower", "headline": "broadband"},
    "bandwidth.video.down": {"label": "Bandwidth down, video in a window", "unit": "kbit/s", "better": "lower", "headline": "broadband"},
    "bandwidth.video.up": {"label": "Bandwidth up, video in a window", "unit": "kbit/s", "better": "lower", "headline": "broadband"},
    "smooth.fps": {"label": "Motion: distinct frames shown", "unit": "fps", "better": "higher", "headline": "broadband"},
    "smooth.freeze_ms": {"label": "Motion: longest freeze", "unit": "ms", "better": "lower", "headline": "broadband"},
    "smooth.lag_ms": {"label": "Motion: age of the frame shown, less the target's own delay", "unit": "ms", "better": "lower", "headline": "broadband"},
    "clarity.psnr_db": {"label": "Settled picture against the target's, PSNR", "unit": "dB", "better": "higher", "headline": "constrained"},
    "clarity.ssim": {"label": "Settled picture against the target's, SSIM", "unit": "", "better": "higher", "headline": "constrained"},
    "clarity.exact_pct": {"label": "Settled picture: pixels exactly the target's", "unit": "%", "better": "higher", "headline": "constrained"},
    "clarity.sharp_ms": {"label": "Time to sharp (45 dB) after motion stops", "unit": "ms", "better": "lower", "headline": "constrained"},
    "resilience.recover_5s": {"label": "Back after a 5 s outage", "unit": "ms", "better": "lower", "headline": "broadband"},
    "resilience.recover_20s": {"label": "Back after a 20 s outage", "unit": "ms", "better": "lower", "headline": "broadband"},
    "server.start_ms": {"label": "Server: start to first HTTPS 200", "unit": "ms", "better": "lower", "headline": "lan"},
    "server.install_mb": {"label": "Server: installed size", "unit": "MB", "better": "lower", "headline": "lan"},
    "server.mem_idle_mb": {"label": "Server: memory, idle", "unit": "MB", "better": "lower", "headline": "lan"},
    "server.mem_session_mb": {"label": "Server: memory, one session open", "unit": "MB", "better": "lower", "headline": "lan"},
    "server.cpu.idle": {"label": "Server CPU, idle session", "unit": "% of a core", "better": "lower", "headline": "broadband"},
    "server.cpu.typing": {"label": "Server CPU, typing", "unit": "% of a core", "better": "lower", "headline": "broadband"},
    "server.cpu.scroll": {"label": "Server CPU, scrolling text", "unit": "% of a core", "better": "lower", "headline": "broadband"},
    "server.cpu.drag": {"label": "Server CPU, a window dragged", "unit": "% of a core", "better": "lower", "headline": "broadband"},
    "server.cpu.video": {"label": "Server CPU, video in a window", "unit": "% of a core", "better": "lower", "headline": "broadband"},
    "browser.cpu.typing": {"label": "Browser CPU, typing", "unit": "% of a core", "better": "lower", "headline": "broadband"},
    "browser.cpu.video": {"label": "Browser CPU, video in a window", "unit": "% of a core", "better": "lower", "headline": "broadband"},
    "browser.heap_mb.typing": {"label": "Page's JS heap, typing", "unit": "MB", "better": "lower", "headline": "broadband"},
    "browser.heap_mb.video": {"label": "Page's JS heap, video in a window", "unit": "MB", "better": "lower", "headline": "broadband"},
}
# The summary's rows: the indicators a reader meets first.
SUMMARY = [
    "first_picture.warm", "first_picture.cold", "input.latency", "bandwidth.idle.down", "bandwidth.typing.down",
    "bandwidth.scroll.down", "bandwidth.drag.down", "bandwidth.video.down", "smooth.fps", "smooth.lag_ms",
    "clarity.psnr_db", "clarity.sharp_ms", "resilience.recover_5s", "resilience.recover_20s", "server.mem_session_mb",
    "server.cpu.video", "browser.cpu.video", "client.code_transfer_kb", "server.start_ms", "server.install_mb",
]


# README.md's table: what a person would notice, each a row of the results (its indicator,
# protocol and profile), in words. A row the run doesn't have is left out.
HEADLINES = [
    ("Frames a second of a video, over a phone's hotspot", "smooth.fps", "vnc", "mobile"),
    ("Frames a second of a video, on a 1 Mbit/s link", "smooth.fps", "vnc", "constrained"),
    ("How far behind the desktop that video is shown, on a 1 Mbit/s link", "smooth.lag_ms", "vnc", "constrained"),
    ("Bandwidth that video takes on broadband", "bandwidth.video.down", "vnc", "broadband"),
    ("A key typed in SSH to its letter on screen, over a phone's hotspot", "input.latency", "ssh", "mobile"),
    ("A click to an RDP desktop's first picture, on broadband", "first_picture.warm", "rdp", "broadband"),
    ("The same on a first visit, nothing cached, over a phone's hotspot", "first_picture.cold", "rdp", "mobile"),
    ("Back after the network drops for 5 s", "resilience.recover_5s", "vnc", "broadband"),
    ("Server CPU while that video plays", "server.cpu.video", "vnc", "broadband"),
    ("Server memory with one SSH session open", "server.mem_session_mb", "ssh", "lan"),
    ("Server start to its first answer", "server.start_ms", "all", "lan"),
    ("Web client download (JS, WASM, CSS)", "client.code_transfer_kb", "ssh", "lan"),
    ("Installed size", "server.install_mb", "all", "lan"),
]
# A unit a thousand of which is the next.
LARGER = {"ms": "s", "kbit/s": "Mbit/s", "kB": "MB"}


class Failed(Exception):
    pass


# --- Numbers ---------------------------------------------------------------------------------------

def quantile(v: list[float], p: float) -> float:
    """The nearest-rank quantile of sorted values: p10 and p90 are values that were seen."""
    return v[min(len(v) - 1, max(0, round(p * (len(v) - 1))))]


def spread(values: list) -> dict:
    """{median, p10, p90, n} of the values that are numbers; n is 0, and the rest null, with none."""
    v = sorted(float(x) for x in values if isinstance(x, (int, float)) and not isinstance(x, bool) and math.isfinite(x))
    if not v:
        return {"median": None, "p10": None, "p90": None, "n": 0}
    return {"median": statistics.median(v), "p10": quantile(v, 0.1), "p90": quantile(v, 0.9), "n": len(v)}


def build_rows(samples: list[dict]) -> list[dict]:
    """The indicator rows of a run's samples ({id, protocol, profile, product, values, unit,
    better}): one for each id, protocol and profile, with each product's spread. Ordered as
    INDICATORS, then by the order the samples came in."""
    rows: dict[tuple, dict] = {}
    for s in samples:
        key = (s["id"], s["protocol"], s["profile"])
        meta = INDICATORS.get(s["id"], {})
        row = rows.setdefault(key, {"id": s["id"], "protocol": s["protocol"], "profile": s["profile"],
                                    "unit": meta.get("unit", s.get("unit", "")), "better": meta.get("better", s.get("better", "lower")),
                                    "_values": {p: [] for p in PRODUCTS}})
        row["_values"][s["product"]] += s["values"]
    order = {k: i for i, k in enumerate(INDICATORS)}
    out = []
    for row in sorted(rows.values(), key=lambda r: order.get(r["id"], len(order))):
        values = row.pop("_values")
        for p in PRODUCTS:
            row[p] = spread(values[p])
        out.append(row)
    return out


def lead(row: dict) -> str | None:
    """Who leads a row: `salsa`, `guacamole` or `level`; None when one of them has no number.

    The one rule: a lead counts when the medians differ by more than 5 % of the larger, or when
    both have at least three samples and their p10–p90 spreads don't overlap. Otherwise the row
    is level."""
    a, b = row["salsa"], row["guacamole"]
    if not a["n"] or not b["n"]:
        return None
    if a["median"] == b["median"]:
        return "level"
    apart = abs(a["median"] - b["median"]) > LEVEL_WITHIN * max(abs(a["median"]), abs(b["median"]))
    clear = min(a["n"], b["n"]) >= SPREAD_SAMPLES and (a["p90"] < b["p10"] or b["p90"] < a["p10"])
    if not (apart or clear):
        return "level"
    lower = "salsa" if a["median"] < b["median"] else "guacamole"
    higher = "guacamole" if lower == "salsa" else "salsa"
    return lower if row["better"] == "lower" else higher


def scoreboard(rows: list[dict]) -> dict:
    counts = {"salsa": 0, "level": 0, "guacamole": 0, "total": 0}
    for row in rows:
        who = lead(row)
        if who is not None:
            counts[who] += 1
            counts["total"] += 1
    return counts


# --- Text ---------------------------------------------------------------------------------------------

def num(x: float | None) -> str:
    """A number to three significant digits, and no more decimals than it needs."""
    if x is None:
        return "–"
    if x == 0:
        return "0"
    digits = max(0, 2 - int(math.floor(math.log10(abs(x)))))
    text = f"{x:.{min(digits, 3)}f}"
    return text.rstrip("0").rstrip(".") if "." in text else text


def cell(s: dict, unit: str, full: bool = True) -> str:
    """`median (p10–p90, n=N)`; the median alone when not `full`."""
    if not s["n"]:
        return "–"
    if not full or s["n"] == 1:
        return num(s["median"])
    return f"{num(s['median'])} ({num(s['p10'])}–{num(s['p90'])}, n={s['n']})"


def lead_word(who: str | None) -> str:
    return {"salsa": "Salsa", "guacamole": "Guacamole", "level": "level", None: "–"}[who]


def label(row_id: str) -> str:
    return INDICATORS.get(row_id, {}).get("label", row_id)


def headline(rows: list[dict], row_id: str) -> str | None:
    """The profile the summary shows an indicator on."""
    profiles = [r["profile"] for r in rows if r["id"] == row_id]
    want = INDICATORS.get(row_id, {}).get("headline")
    return want if want in profiles else (profiles[0] if profiles else None)


def summary_table(rows: list[dict]) -> list[str]:
    """One line an indicator: on its headline profile each protocol's two medians, Salsa's
    first, the leader's in bold; then who leads how often over every profile and protocol."""
    out = ["| Indicator | Profile | SSH | VNC | RDP | Over all profiles |", "|---|---|---|---|---|---|"]
    by = {(r["id"], r["protocol"], r["profile"]): r for r in rows}
    for row_id in SUMMARY:
        profile = headline(rows, row_id)
        if profile is None:
            continue
        mine = [r for r in rows if r["id"] == row_id]
        unit = mine[0]["unit"]
        cells = []
        for protocol in ("ssh", "vnc", "rdp"):
            r = by.get((row_id, protocol, profile)) or (by.get((row_id, "all", profile)) if protocol == "ssh" else None)
            if r is None or lead(r) is None:
                cells.append("–")
                continue
            a, b, who = num(r["salsa"]["median"]), num(r["guacamole"]["median"]), lead(r)
            a = f"**{a}**" if who == "salsa" else a
            b = f"**{b}**" if who == "guacamole" else b
            cells.append(f"{a} / {b}")
        if all(r["protocol"] == "all" for r in mine):
            cells = [cells[0], "", ""]
        s = scoreboard(mine)
        over = f"Salsa {s['salsa']}, level {s['level']}, Guacamole {s['guacamole']}"
        out.append(f"| {label(row_id)}{', ' + unit if unit else ''} | {profile} | {' | '.join(cells)} | {over} |")
    return out


def score_line(rows: list[dict]) -> str:
    s = scoreboard(rows)
    return f"**Salsa leads {s['salsa']}, level {s['level']}, Guacamole leads {s['guacamole']}, of {s['total']} rows.**"


def run_line(data: dict) -> str:
    g = data.get("guacamole", {})
    versions = g.get("versions", {})
    guac = ", ".join(f"{k} {v}" for k, v in versions.items()) or "?"
    b = data.get("browser", {})
    m = data.get("machine", {})
    return (f"Run `{data.get('started', '?')}`{' (quick)' if data.get('mode') == 'quick' else ''}: "
            f"Salsa `{data.get('salsa', {}).get('version', '?')}` at `{data.get('salsa', {}).get('commit', '?')}`; "
            f"Guacamole ({g.get('mode', '?')} mode: {guac}); "
            f"{b.get('name', 'browser')} {b.get('version', '?')}{' (' + b['channel'] + ')' if b.get('channel') else ''}, headless; "
            f"{m.get('cores', '?')} cores, {m.get('arch', '?')}, Linux {m.get('kernel', '?')}.")


def clip_words(clip: str, protocol: str, profile: str) -> str:
    """A clip in a sentence's worth of words: what is done, and over which link."""
    return f"{CLIP_WORDS[clip].format(protocol=PROTOCOLS[protocol])}, over {PROFILE_WORDS.get(profile, profile)}"


def video_lines(clips: list[tuple[str, str, str]], sheet: bool) -> list[str]:
    """Each clip's side-by-side video: its words, then the animation, which links to the whole
    video; with `sheet`, the still pictures under it."""
    out: list[str] = []
    for clip, protocol, profile in clips:
        stem = f"{MEDIA}/{clip}-{protocol}-{profile}"
        words = clip_words(clip, protocol, profile)
        out += [f"**{words}** (`{profile}`)", "",
                f"[![{words}: Salsa on the left, Guacamole on the right]({stem}.webp)]({stem}.webm)", ""]
        if sheet:
            out += [f"![The same at a few instants]({stem}-sheet.png)", ""]
    return out


def page_clips(data: dict) -> list[tuple[str, str, str]]:
    """Every clip of the videos' plan that is on a profile of the run."""
    # Run with `python3 -I`, this file's directory isn't on the path.
    if str(HERE) not in sys.path:
        sys.path.insert(0, str(HERE))
    import compose
    return compose.takes(list(data.get("profiles", {})) or list(PROFILE_WORDS), more=True)


def value_words(x: float, unit: str) -> str:
    """A value in the unit a person reads at a glance: `0.38 s`, not `378 ms`, from a thousand
    up (`20 ms` stays); two significant digits, three from a hundred up, and no `.0`."""
    if unit in LARGER and abs(x) >= 1000:
        x, unit = x / 1000, LARGER[unit]
    if x == 0:
        text = "0"
    elif abs(x) >= 100:
        text = f"{x:,.0f}"
    else:
        text = f"{x:.{max(0, 1 - int(math.floor(math.log10(abs(x)))))}f}"
        text = text.rstrip("0").rstrip(".") if "." in text else text
    return f"{text} %" if unit == "% of a core" else f"{text} {unit}".strip()


def times_words(row: dict) -> str:
    """How far apart a row's two medians are, in the leader's favour: `7.1× faster`."""
    who = lead(row)
    a, b = row["salsa"]["median"], row["guacamole"]["median"]
    if who == "level" or min(a, b) <= 0:
        return "level" if who == "level" else "–"
    ratio = max(a, b) / min(a, b)
    text = f"{ratio:.1f}".rstrip("0").rstrip(".") if ratio < 10 else f"{ratio:.0f}"
    word = "more" if row["better"] == "higher" else ("faster" if row["unit"] == "ms" else "less")
    return f"{text}× {word}" if who == "salsa" else f"Guacamole, {text}× {word}"


def headline_table(rows: list[dict]) -> list[str]:
    """README.md's table: HEADLINES' rows of the run, each product's median in words, the
    leader's in bold, and how far apart they are."""
    by = {(r["id"], r["protocol"], r["profile"]): r for r in rows}
    out = ["| | Salsa | Guacamole | |", "|---|--:|--:|---|"]
    for words, row_id, protocol, profile in HEADLINES:
        r = by.get((row_id, protocol, profile))
        if r is None or lead(r) is None:
            continue
        a, b = value_words(r["salsa"]["median"], r["unit"]), value_words(r["guacamole"]["median"], r["unit"])
        who = lead(r)
        a = f"**{a}**" if who == "salsa" else a
        b = f"**{b}**" if who == "guacamole" else b
        out.append(f"| {words} | {a} | {b} | {times_words(r)} |")
    return out


def render_readme(data: dict) -> str:
    """README.md's block: one video, the table of what a person would notice, the score and
    where the rest is, two more videos, and the run in small print."""
    rows = data["rows"]
    first, *more = README_VIDEOS
    return "\n".join([
        *video_lines([first], False),
        "Both products, recorded one after the other on the same shaped link and shown at true speed. The line "
        "under each is read from its own pictures; the picture links to the whole video.", "",
        *headline_table(rows), "",
        "Each number is the median of the run below. " + score_line(rows) + " Every row on every link, and each row "
        "where Guacamole leads, is in [the full report](docs/reports/bench.md).", "",
        *video_lines(more, False),
        f"<sub>{run_line(data)}</sub>",
    ]).rstrip("\n")


def guacamole_leads(rows: list[dict]) -> list[str]:
    out = []
    for r in rows:
        if lead(r) == "guacamole":
            out.append(f"- {label(r['id'])}, {PROTOCOLS.get(r['protocol'], r['protocol'])}, `{r['profile']}`: "
                       f"Guacamole {cell(r['guacamole'], r['unit'], False)} against Salsa {cell(r['salsa'], r['unit'], False)}"
                       f"{' ' + r['unit'] if r['unit'] else ''}")
    return out


def full_tables(rows: list[dict]) -> list[str]:
    out: list[str] = []
    seen: list[str] = []
    for r in rows:
        if r["id"] not in seen:
            seen.append(r["id"])
    for row_id in seen:
        mine = [r for r in rows if r["id"] == row_id]
        unit = mine[0]["unit"]
        better = mine[0]["better"]
        out += ["", f"**{label(row_id)}**{' (' + unit + ')' if unit else ''}, {better} is better (`{row_id}`).", "",
                "| Profile | Protocol | Salsa | Guacamole | Leads |", "|---|---|---|---|---|"]
        for r in mine:
            out.append(f"| {r['profile']} | {PROTOCOLS.get(r['protocol'], r['protocol'])} | {cell(r['salsa'], unit)} | "
                       f"{cell(r['guacamole'], unit)} | {lead_word(lead(r))} |")
    return out


def profiles_table(data: dict) -> list[str]:
    out = ["| Profile | Round trip | Down | Up | Echoes lost | Held |", "|---|---|---|---|---|---|"]
    for name, p in data.get("profiles", {}).items():
        m = p.get("measured", {})
        kbit = lambda x: "–" if x is None else f"{num(x)} kbit/s"  # noqa: E731
        out.append(f"| `{name}` | {num(m.get('rtt_ms'))} ms | {kbit(m.get('down_kbit'))} | {kbit(m.get('up_kbit'))} | "
                   f"{num(m.get('round_trip_loss_pct'))} % | {'yes' if p.get('ok') else 'NO'} |")
    return out


def sessions_table(data: dict) -> list[str]:
    """How Salsa's sessions travelled, by profile and protocol: every transport (and why it
    was that one), egress and codec that was seen, with how many sessions."""
    seen: dict[tuple, dict] = {}
    for s in data.get("sessions", []):
        if s.get("product") != "salsa":
            continue
        codecs = "+".join(sorted({v.get("codec", "?") for v in s.get("video_streams", [])})) or "–"
        why = f" ({s['transport_why']})" if s.get("transport_why") else ""
        what = f"{s.get('transport') or '?'}{why}, {s.get('egress') or '–'}, {codecs}"
        counts = seen.setdefault((s["profile"], s["protocol"]), {})
        counts[what] = counts.get(what, 0) + 1
    out = ["| Profile | Protocol | Transport (why), egress, video codec (sessions) |", "|---|---|---|"]
    for (profile, protocol), counts in seen.items():
        text = "; ".join(f"{what} ({n})" for what, n in sorted(counts.items()))
        out.append(f"| {profile} | {PROTOCOLS.get(protocol, protocol)} | {text} |")
    return out


def outcomes_table(data: dict) -> list[str]:
    out = ["| Protocol | Outage | Product | Back after | Same session | Person had to act |", "|---|---|---|---|---|---|"]
    yes = lambda x: "–" if x is None else ("yes" if x else "no")  # noqa: E731
    for o in data.get("outcomes", {}).get("resilience", []):
        back = "not within the wait" if o.get("recover_ms") is None else f"{num(o['recover_ms'])} ms"
        out.append(f"| {PROTOCOLS.get(o['protocol'], o['protocol'])} | {o['drop_s']} s | {PRODUCTS.get(o['product'], o['product'])} | "
                   f"{back} | {yes(o.get('same_session'))} | {yes(o.get('acted'))} |")
    return out


def sharp_table(data: dict) -> list[str]:
    """Time to sharp, try by try: a try that never got there has no time, and says how close
    the picture was when the wait ended."""
    tries = data.get("outcomes", {}).get("sharp", [])
    if not tries:
        return ["Not measured in this run."]
    groups: dict[tuple, list] = {}
    for t in tries:
        groups.setdefault((t["profile"], t["protocol"], t["product"]), []).append(t)
    failed: dict[tuple, int] = {}
    for f in data.get("outcomes", {}).get("failures", []):
        if f.get("during") == "time to sharp":
            key = (f["profile"], f["protocol"], f["product"])
            failed[key] = failed.get(key, 0) + 1
    out = ["| Profile | Protocol | Product | Sharp within the wait | Each try |", "|---|---|---|---|---|"]
    for (profile, protocol, product), mine in groups.items():
        lost = failed.get((profile, protocol, product), 0)
        if lost >= len(mine):
            # No try of these says anything of sharpness: the session ended under each.
            out.append(f"| {profile} | {PROTOCOLS.get(protocol, protocol)} | {PRODUCTS.get(product, product)} | – | "
                       f"the session failed in each of {len(mine)}: see the sessions that failed |")
            continue
        each = ", ".join(f"{num(t['sharp_ms'])} ms" if t["sharp_ms"] is not None
                         else "the motion never showed" if t.get("shown") is False
                         else f"never ({num(t['reached_db'])} dB after {t['window_s']} s)"
                         for t in mine)
        out.append(f"| {profile} | {PROTOCOLS.get(protocol, protocol)} | {PRODUCTS.get(product, product)} | "
                   f"{sum(t['sharp_ms'] is not None for t in mine)} of {len(mine)} | {each}"
                   f"{f' ({lost} of these with the session failed)' if lost else ''} |")
    return out


def scene_delay_line(data: dict) -> str:
    delays = sorted(d["ms"] for d in data.get("scene_delays", []) if isinstance(d.get("ms"), (int, float)))
    if not delays:
        return "The motion scene's own display delay wasn't measured in this run."
    return (f"The motion scene's own display delay, measured before each watch and taken off the frames' age: "
            f"{num(statistics.median(delays))} ms at the median ({num(delays[0])}–{num(delays[-1])}, n={len(delays)}).")


def failures_table(data: dict) -> list[str]:
    """The sessions that ended under the work, which then has no number."""
    failures = data.get("outcomes", {}).get("failures", [])
    if not failures:
        return ["None: every session lived through its work."]
    out = ["| Profile | Protocol | Product | During | The product's word for it |", "|---|---|---|---|---|"]
    for f in failures:
        out.append(f"| {f['profile']} | {PROTOCOLS.get(f['protocol'], f['protocol'])} | {PRODUCTS.get(f['product'], f['product'])} | "
                   f"{f['during']} | {str(f['why']).replace('|', '/')} |")
    return out


# A machine that had no CPU left for a tenth of the run or more: its numbers are of its
# scheduler, whichever product they favour.
SATURATED_P90_PCT = 90.0


def saturated(data: dict) -> bool:
    """Whether the run's machine was the limit: every core busy, or nearly, at the 90th
    percentile of the run's samples of it."""
    p90 = data.get("load", {}).get("cpu_busy_p90_pct")
    return isinstance(p90, (int, float)) and p90 >= SATURATED_P90_PCT


def render_page(data: dict) -> str:
    """docs/reports/bench.md's block: everything."""
    rows = data["rows"]
    leads = guacamole_leads(rows)
    load = data.get("load", {})
    out = [
        run_line(data), "",
        "## In short", "",
        "Each cell is Salsa / Guacamole, the medians, the leader's in bold. The last column counts "
        "who leads over every profile and protocol the indicator was measured on.", "",
        *summary_table(rows), "", score_line(rows), "",
        "## Side by side", "",
        "Short clips of both products doing the same thing, recorded one after the other on the same link and put "
        "side by side at their true speed, Salsa on the left. The line under each product is read from its own "
        "pictures in that clip (bench/README.md, \"The videos\"), so it is that recording's number, not the "
        "tables' median. Each animation links to the whole video.", "",
        *video_lines(page_clips(data), True),
        "## Where Guacamole leads", "",
        *(leads or ["Nowhere in this run."]), "",
        "## Every row", "",
        "The median, then (p10–p90, n). A row with one sample has no spread.",
        *full_tables(rows), "",
        "## Time to sharp, try by try", "",
        "Sharp is 45 dB PSNR or better against the target's own framebuffer, and staying so.", "",
        *sharp_table(data), "",
        "## Sessions that failed", "", *failures_table(data), "",
        "## How Salsa's sessions travelled", "", *sessions_table(data), "",
        "## Outages", "", *outcomes_table(data), "",
        "## The link, as measured", "", *profiles_table(data), "", scene_delay_line(data), "",
        "## The machine while it ran", "",
        f"{num(load.get('cpu_busy_mean_pct'))} % of its CPU busy on average ({num(load.get('cpu_busy_p90_pct'))} % at p90, "
        f"the run's own browser and both products included); the 1-minute load {num(load.get('load1_mean'))} on average, "
        f"{num(load.get('load1_max'))} at most, sampled every 5 s (n={load.get('n', 0)}). "
        f"The run took {num((data.get('elapsed_s') or 0) / 60)} min.",
    ]
    if saturated(data):
        out += ["", f"**The machine was the limit of this run:** {num(load.get('cpu_busy_p90_pct'))} % busy at p90 is "
                f"{num(SATURATED_P90_PCT)} % or more, so its numbers say how the machine shared its cores, not how the "
                "products differ. The bench workflow publishes no such run."]
    if data.get("notes"):
        out += ["", "## Notes from the run", "", *[f"- {n}" for n in data["notes"]]]
    return "\n".join(out)


# --- Files -------------------------------------------------------------------------------------------

def validate(data: dict) -> None:
    if data.get("schema") != SCHEMA or data.get("kind") != "salsa-bench":
        raise Failed(f"not a results file of schema {SCHEMA}")
    for key in ("started", "salsa", "guacamole", "browser", "machine", "profiles", "samples", "rows"):
        if key not in data:
            raise Failed(f"the results have no {key}")
    if data["rows"] != build_rows(data["samples"]):
        raise Failed("the results' rows aren't those of their samples")


def load(path: Path) -> dict:
    try:
        data = json.loads(path.read_text())
    except (OSError, ValueError) as e:
        raise Failed(f"{path}: {e}") from None
    validate(data)
    return data


def block(text: str) -> str | None:
    if BEGIN not in text or END not in text:
        return None
    return text.split(BEGIN, 1)[1].split(END, 1)[0].strip("\n")


def with_block(text: str, body: str) -> str:
    head, rest = text.split(BEGIN, 1)
    return f"{head}{BEGIN}\n{body}\n{END}{rest.split(END, 1)[1]}"


def targets(data: dict) -> list[tuple[Path, str, bool]]:
    """Each file with a block, what the block must be, and whether the file must have one:
    both must."""
    return [(PAGE, render_page(data), True), (README, render_readme(data), True)]


def write(data: dict) -> list[str]:
    done = []
    for path, body, required in targets(data):
        text = path.read_text()
        if block(text) is None:
            if required:
                raise Failed(f"{path.relative_to(ROOT)} has no {BEGIN} … {END}")
            continue
        path.write_text(with_block(text, body))
        done.append(str(path.relative_to(ROOT)))
    return done


def check(data: dict) -> list[str]:
    bad = []
    for path, body, required in targets(data):
        have = block(path.read_text())
        if have is None:
            if required:
                bad.append(f"{path.relative_to(ROOT)} has no {BEGIN} … {END}")
        elif have != body:
            bad.append(f"{path.relative_to(ROOT)}: its block isn't what the results render (bench/run report --readme)")
    return bad


def main(argv: list[str] | None = None) -> int:
    argv = sys.argv[1:] if argv is None else argv
    if not argv or argv[0] not in ("render", "write", "check", "machine"):
        print(__doc__, file=sys.stderr)
        return 2
    path = Path(argv[1]) if len(argv) > 1 else RESULTS
    try:
        data = load(path)
        if argv[0] == "render":
            print(render_page(data))
        elif argv[0] == "machine":
            load_ = data.get("load", {})
            said = f"{num(load_.get('cpu_busy_p90_pct'))} % of the machine's CPU busy at p90 ({data.get('machine', {}).get('cores', '?')} cores)"
            if saturated(data):
                print(f"report: {said}: the machine was the limit of this run ({num(SATURATED_P90_PCT)} % or more)", file=sys.stderr)
                return 3
            print(f"report: {said}: the machine kept up")
        elif argv[0] == "write":
            for name in write(data):
                print(f"report: wrote {name}")
        else:
            bad = check(data)
            for line in bad:
                print(f"report: {line}", file=sys.stderr)
            if bad:
                return 1
            print(f"report: README.md and docs/reports/bench.md are what {path.name} renders")
    except Failed as e:
        print(f"report: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
