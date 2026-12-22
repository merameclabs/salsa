#!/usr/bin/env python3
"""The side-by-side measures' report against its run (the check docs.measures).

docs/reports/guacamole-measures.md puts numbers on Salsa beside Guacamole 1.6: the time to a first
picture, input latency and bandwidth, for SSH, VNC and RDP. They were measured in a lab, and the
run's data is beside the report, docs/reports/guacamole-measures.json.

    measures.py check  [DATA]   the report's numbers are those of the run beside it, which names the
                                commit and both products' versions
    measures.py report [DATA]   writes the report's numbers (between its markers) from a run's data

These are a lab's numbers, not limits: nothing fails on a number. test_measures.py, beside this
file, holds the tables and the check. Run with `python3 -I`.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import statistics
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
REPORT = ROOT / "docs/reports/guacamole-measures.md"
DATA = ROOT / "docs/reports/guacamole-measures.json"
BEGIN, END = "<!-- measures:begin (checks/docs/measures.py report writes this part) -->", "<!-- measures:end -->"
PROTOCOLS = ("ssh", "vnc", "rdp")
# RDP again, Guacamole only, on a connection with the RDP performance flags Salsa's sessions ask
# for (wallpaper and themes on; Guacamole's defaults turn them off): the same picture to send.
VARIANTS = {"rdp-full": "RDP, Guacamole with wallpaper and themes"}
LABELS = {**{p: p.upper() for p in PROTOCOLS}, **VARIANTS}
PRODUCTS = {"salsa": "Salsa", "guac": "Guacamole"}
WORKS = {"idle": "idle", "typing": "typing", "scroll": "scrolling text", "drag": "a window dragged"}
SECONDS = {"idle": 30, "typing": 20, "scroll": 20, "drag": 20}


class Failed(Exception):
    pass


# --- Numbers ---------------------------------------------------------------------------------------

def quantile(v: list[float], p: float) -> float:
    """The nearest-rank quantile of sorted values: p10 and p90 are values that were seen."""
    return v[min(len(v) - 1, max(0, round(p * (len(v) - 1))))]


def spread(values: list) -> dict:
    v = sorted(x for x in values if x is not None)
    if not v:
        return {"n": 0, "lost": len(values)}
    return {"n": len(v), "lost": len(values) - len(v), "median": statistics.median(v), "p10": quantile(v, 0.1),
            "p90": quantile(v, 0.9), "min": v[0], "max": v[-1]}


def ms(values: list) -> str:
    """`median (p10–p90), n`: a time's spread over its repeats."""
    s = spread(values)
    if s["n"] == 0:
        return f"none of {s['lost']}"
    lost = f", {s['lost']} not seen" if s["lost"] else ""
    return f"{s['median']:.0f} ms ({s['p10']:.0f}–{s['p90']:.0f}, n={s['n']}{lost})"


def rate(runs: list[dict], way: str) -> str:
    """`median (min–max)` in kbit/s over the repeats: the bytes one way over each run's seconds."""
    if not runs:
        return "–"
    v = sorted(r[way] * 8 / 1000 / r["seconds"] for r in runs)
    fmt = (lambda x: f"{x:.0f}") if v[-1] >= 10 else (lambda x: f"{x:.1f}")
    return f"{fmt(statistics.median(v))} ({fmt(v[0])}–{fmt(v[-1])})"


def median_of(values: list) -> float | None:
    v = [x for x in values if x is not None]
    return statistics.median(v) if v else None


def kbits(runs: list[dict], way: str) -> list[float]:
    return sorted(r[way] * 8 / 1000 / r["seconds"] for r in runs)


def bounds(v: list[float], unit: str) -> tuple[float, float]:
    """A measure's spread as the tables show it: p10–p90 for times, min–max for rates."""
    return (quantile(v, 0.1), quantile(v, 0.9)) if unit == "ms" else (v[0], v[-1])


def comparisons(res: dict) -> tuple[list[str], list[str]]:
    """Every measure Salsa and Guacamole both have, by their medians: where Salsa is slower or
    heavier, and where it is quicker or lighter, each a line. Times and both directions of every
    piece of work; RDP against each Guacamole row (as the pair sets it up, and the variants).
    A measure that is the same at the precision shown is in neither."""
    worse, better = [], []
    for proto in PROTOCOLS:
        salsa = res.get(proto, {}).get("salsa")
        if salsa is None:
            continue
        guacs = [(None, res.get(proto, {}).get("guac"))]
        guacs += [(VARIANTS[v], res[v]["guac"]) for v in VARIANTS if v.startswith(proto + "-") and "guac" in res.get(v, {})]
        guacs = [(lbl, g) for lbl, g in guacs if g is not None]
        rows = []  # (what, Salsa's values, [(label, Guacamole's values)], how a value reads, unit)
        for key, what in (("first_picture_ms", "first picture"), ("key_ms", "input latency")):
            rows.append((what, sorted(x for x in salsa.get(key, []) if x is not None),
                         [(lbl, sorted(x for x in g.get(key, []) if x is not None)) for lbl, g in guacs], "ms"))
        for w in WORKS:
            for way in ("down", "up"):
                s_runs = salsa.get("bandwidth", {}).get(w)
                if not s_runs:
                    continue
                gs = [(lbl, kbits(g["bandwidth"][w], way)) for lbl, g in guacs if g.get("bandwidth", {}).get(w)]
                rows.append((f"{WORKS[w]}, {way}", kbits(s_runs, way), gs, "kbit/s"))
        for what, sv, gs, unit in rows:
            if not sv:
                continue
            fmt = (lambda x: f"{x:.0f}") if unit == "ms" or max(sv) >= 10 else (lambda x: f"{x:.1f}")
            s_med = statistics.median(sv)
            parts, slower, quicker = [], False, False
            for lbl, gv in gs:
                if not gv:
                    continue
                g_med = statistics.median(gv)
                if fmt(s_med) == fmt(g_med):
                    continue
                slower |= s_med > g_med
                quicker |= s_med < g_med
                r = s_med / g_med if g_med else None
                ratio = "Guacamole none" if r is None else f"{r:.2f} ×" if abs(r - 1) < 0.1 else f"{r:.1f} ×"
                # The spreads: p10–p90 for times, min–max for rates.
                (s_lo, s_hi), (g_lo, g_hi) = bounds(sv, unit), bounds(gv, unit)
                overlap = "; the spreads overlap" if s_lo <= g_hi and g_lo <= s_hi else ""
                who = "Guacamole" if lbl is None else lbl.removeprefix(f"{LABELS[proto]}, ")
                parts.append(f"{who} {fmt(g_med)} ({ratio}{overlap})")
            if not parts:
                continue
            line = f"{LABELS[proto]}, {what}: Salsa {fmt(s_med)} {unit}, " + ", ".join(parts)
            if slower:
                worse.append(line)
            if quicker and not slower:
                better.append(line)
    return worse, better


def isolation(rig: dict) -> str:
    """How the run was kept from other work on this machine, and its load while it went."""
    load = rig.get("load", {})
    busy = [x * 100 for x in load.get("cpu_busy", [])]
    la = load.get("loadavg_1m", [])
    turn = rig.get("turn", {})
    held = turn.get("held")
    if held and turn.get("per_protocol"):
        waits = ", ".join(f"{LABELS.get(w['protocol'], w['protocol'])} waited {w['waited_s']:.0f} s and held it "
                          f"{(w.get('held_s') or 0) / 60:.0f} min" for w in turn.get("waits", []))
        text = ("Each protocol's measures held the machine's lock (GATE_TURN), which every check run and browser "
                f"run takes, so none ran beside them; it was given up between protocols ({waits})")
    else:
        text = ("The run held the machine's lock (GATE_TURN), which every check run and browser run takes, so "
                "none ran beside it" if held else "The run didn't hold the machine's lock: check runs may have gone beside it")
    if busy and la:
        b, l = sorted(busy), sorted(la)
        text += (f". This machine ({load.get('cores', '?')} cores) while it went: {statistics.median(b):.0f} % of its CPU "
                 f"busy (p90 {quantile(b, 0.9):.0f} %, the run's own browser included), the 1-minute load "
                 f"{statistics.median(l):.2f} (max {l[-1]:.2f}), sampled every 10 s, n={len(b)}.")
    else:
        text += ". This machine's load wasn't recorded."
    return text


def path_text(run: dict, res: dict) -> str:
    """The network path's round trip, as the run recorded it: the host's TCP's (`path_rtt`, each
    connection's least, over every protocol's session), or before it a TCP connection from the
    machine that ran it, which its egress proxy answers at once."""
    if not any("path_rtt" in r for products in res.values() for r in products.values()):
        return (f"The network path's round trip (a TCP connection from here): Salsa {ms(run['rig']['rtt_ms_salsa'])}, "
                f"Guacamole {ms(run['rig']['rtt_ms_guac'])}.")
    least = {p: [x for products in res.values() for x in products.get(p, {}).get("path_rtt", {}).get("least_ms", [])]
             for p in PRODUCTS}
    return ("The network path's round trip (the least the pair's host's TCP saw on each of the browser's "
            "connections to the product, `ss -ti`, while each protocol's session was open): "
            f"Salsa {ms(least['salsa'])}, Guacamole {ms(least['guac'])}.")


def render(data: dict) -> str:
    """The report's numbers, from a run's data: what `report` writes and `check` compares."""
    run, res = data["run"], data["results"]
    v = {k: run["versions"].get(k, "?") for k in ("salsa", "salsa_commit", "guacamole", "guacd")}
    lines = [
        f"Run `{run['id']}`: Salsa {salsa_version(v['salsa'])} at `{v['salsa_commit'][:8]}`, Guacamole "
        f"`{v['guacamole']}` (guacd `{v['guacd']}`), "
        f"measured by the measuring tool at `{run['tool_commit']}`; {run['rig']['browser']}, "
        f"{run['rig']['viewport']['width']}×{run['rig']['viewport']['height']}. "
        f"The data: [`guacamole-measures.json`](guacamole-measures.json).",
        "",
        f"The rig's own floor (a key to its picture on a page that draws at once, no network): "
        f"{ms(run['rig']['floor_ms'])}. {path_text(run, res)}",
        "",
        isolation(run["rig"]),
        "",
        "**Time to a first picture and input latency:** the median, (p10–p90) and the number of samples.",
        "",
        "| Protocol | Measure | Salsa | Guacamole |",
        "|---|---|---|---|",
    ]
    for proto in LABELS:
        if proto not in res:
            continue
        r = res[proto]
        for key, label in (("first_picture_ms", "first picture"), ("key_ms", "input latency")):
            cells = [ms(r[p][key]) if p in r else "–" for p in PRODUCTS]
            lines.append(f"| {LABELS[proto]} | {label} | {cells[0]} | {cells[1]} |")
    lines += [
        "",
        "**Bandwidth:** kbit/s between the browser and the product, as the pair's host counted the IP "
        "bytes, the median and (min–max) over the repeats.",
        "",
        "| Protocol | Work | Salsa down | Salsa up | Guacamole down | Guacamole up |",
        "|---|---|---|---|---|---|",
    ]
    for proto in LABELS:
        if proto not in res:
            continue
        r = res[proto]
        works = [w for w in WORKS if any(w in r.get(p, {}).get("bandwidth", {}) for p in PRODUCTS)]
        for w in works:
            cells = []
            for p in PRODUCTS:
                runs = r.get(p, {}).get("bandwidth", {}).get(w, [])
                cells += [rate(runs, "down"), rate(runs, "up")]
            n = max(len(r.get(p, {}).get("bandwidth", {}).get(w, [])) for p in PRODUCTS)
            lines.append(f"| {LABELS[proto]} | {WORKS[w]} ({SECONDS[w]} s, ×{n}) | " + " | ".join(cells) + " |")
    worse, better = comparisons(res)
    lines += ["", "**Where Salsa is slower or heavier**, by the medians above (each against every Guacamole row of its "
              "protocol, with Salsa's median over Guacamole's):", ""]
    lines += [f"- {x}" for x in worse] or ["- nowhere"]
    lines += ["", "**Where Salsa is quicker or lighter:**", ""]
    lines += [f"- {x}" for x in better] or ["- nowhere"]
    return "\n".join(lines)


def salsa_version(text: str) -> str:
    """Salsa's version from its `/version` (JSON: `version` and `commit`), as the run recorded it."""
    try:
        return f"`{json.loads(text)['version']}`"
    except (ValueError, KeyError, TypeError):
        return f"`{text}`"


def section(text: str) -> str:
    if BEGIN not in text or END not in text:
        raise Failed(f"{REPORT.relative_to(ROOT)} has no {BEGIN} … {END}")
    return text.split(BEGIN, 1)[1].split(END, 1)[0].strip("\n")


def validate(data: dict) -> list[str]:
    """What a run's data must hold to back the report: the commit and both products' versions, and
    for each protocol each product's samples of each measure."""
    errors = []
    run = data.get("run", {})
    for key in ("id", "started", "finished", "tool_commit"):
        if not run.get(key):
            errors.append(f"the run has no {key}")
    v = run.get("versions", {})
    for key in ("salsa", "salsa_commit", "guacamole", "guacd"):
        if not v.get(key):
            errors.append(f"the run names no {key} version")
    if v.get("salsa_commit") and not re.fullmatch(r"[0-9a-f]{7,40}", v["salsa_commit"]):
        errors.append(f"Salsa's commit {v['salsa_commit']!r} isn't a commit")
    rig = run.get("rig", {})
    want = "{width}x{height}".format(**rig["viewport"]) if rig.get("viewport") else None
    if not rig.get("turn", {}).get("held"):
        errors.append("the run didn't hold the machine's lock (GATE_TURN)")
    if not rig.get("load", {}).get("cpu_busy"):
        errors.append("the run recorded no load of the machine")
    for proto in data.get("results", {}):
        for p, r in data["results"][proto].items():
            sizes = r.get("frame_sizes")
            if not sizes:
                errors.append(f"{proto} {p}: no frame_sizes (the pictures' sizes)")
            elif want and sizes != [want]:
                errors.append(f"{proto} {p}: pictures of {', '.join(sizes)}, not the viewport's {want}")
    for proto in PROTOCOLS:
        for p in PRODUCTS:
            r = data.get("results", {}).get(proto, {}).get(p)
            if r is None:
                errors.append(f"no {proto} results for {p}")
                continue
            for key in ("first_picture_ms", "key_ms"):
                if not [x for x in r.get(key, []) if x is not None]:
                    errors.append(f"{proto} {p}: no {key}")
            if not r.get("bandwidth"):
                errors.append(f"{proto} {p}: no bandwidth")
    return errors


def load_data(data_path: Path) -> dict:
    try:
        return json.loads(data_path.read_text())
    except (OSError, ValueError) as e:
        raise Failed(f"no run's data in {data_path}: {e}") from e


def report(data_path: Path) -> None:
    data = load_data(data_path)
    text = REPORT.read_text()
    section(text)  # the markers are there
    head, rest = text.split(BEGIN, 1)
    tail = rest.split(END, 1)[1]
    REPORT.write_text(f"{head}{BEGIN}\n{render(data)}\n{END}{tail}")


def check(data_path: Path) -> int:
    data = load_data(data_path)
    errors = validate(data)
    if section(REPORT.read_text()) != render(data):
        errors.append(f"{REPORT.relative_to(ROOT)}'s numbers aren't those of {os.path.relpath(data_path, ROOT)}: "
                      "`checks/docs/measures.py report` writes them")
    for e in errors:
        print(f"measures check: {e}", file=sys.stderr)
    if not errors:
        print(f"measures check: the report's numbers are run {data['run']['id']}'s")
    return 1 if errors else 0


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    for cmd in ("report", "check"):
        s = sub.add_parser(cmd)
        s.add_argument("data", nargs="?", default=str(DATA))
    a = ap.parse_args(argv)
    try:
        if a.cmd == "report":
            report(Path(a.data))
            return 0
        return check(Path(a.data))
    except Failed as e:
        print(f"measures: {e}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
