#!/usr/bin/env python3
"""Gate 42: docs/desktops.md agrees with the record, where a program can tell. Run with `python3 -I`
from the repository root.

Against docs/reports/m2-interop.json:
- the Tested hosts table: each Windows Server's GFX version, the codecs its Text column names, the
  H.264 codec of its Video column, and what its re-advertise did; GNOME's version; and the sentence
  under it, with W for Windows and for GNOME;
- every probe output line the RDP part quotes in a code block or in backticks (`codecs:`, `h264:`,
  `commands:`, `frames:`, `epoch:` and `window:` lines with numbers in them) is a line the probe
  prints for some cell's report in the record, or for the dev shell's hosts, which LOCAL lists;
- the `gfx.commands` row names every command the record counted.

Against the justfile: every `rdp hosts: …` and `rdp epochs: …` line the doc quotes is one it prints.

This holds the examples and the table to the record. It can't read prose.
Prints `ok: …`, or every problem as a `FAIL: …` line and exits 1.
"""

import json
import os
import pathlib
import re
import sys

ROOT = pathlib.Path(os.environ.get("REPO_ROOT") or ".").resolve()
DOC = pathlib.Path(os.environ.get("DOCS_AGREE_DOC") or ROOT / "docs" / "desktops.md")
RECORD = ROOT / "docs" / "reports" / "m2-interop.json"
JUSTFILE = ROOT / "justfile"

# Lines the doc may quote that no cell of the record printed: the dev shell's own hosts.
LOCAL = {
    # The dev shell's shadow server keeps sending through the hold.
    "window: W frames unacknowledged in 3000 ms, and the host didn't wait",
}

problems: list[str] = []


def fail(msg: str) -> None:
    problems.append(msg)


def lines_of(report: dict) -> list[str]:
    """The summary lines `salsa rdp probe` prints for a report (crates/salsa-adapter rdp/watch.rs)."""
    out = []
    gfx = report.get("gfx")
    if isinstance(gfx, dict):
        line = f"frames: {gfx['frames']}"
        if report.get("fps_max") is not None:
            line += f" (at most {report['fps_max']} in a second)"
        out.append(line)

        def listed(counts: dict, sizes: dict | None) -> str:
            if not counts:
                return "none"
            return ", ".join(f"{k} {n} ({sizes[k]} bytes)" if sizes else f"{k} {n}"
                             for k, n in sorted(counts.items()))

        out.append("codecs: " + listed(gfx["codecs"], gfx["codec_bytes"]))
        h = gfx["h264"]
        if h["views"]:
            out.append(f"h264: {h['codec']}, {h['views']} views ({h['idr']} IDR)")
        out.append("commands: " + listed(gfx["commands"], None))
    e = report.get("epoch")
    if isinstance(e, dict):
        if e["reset"] is True and report.get("windows") is True:
            line = (f"epoch: no in-channel reset ({e['caps']} confirmed; the reset that followed, "
                    f"repainted in {e['repaint_ms']:.0f} ms, was Windows' own)")
        elif e["reset"] is True:
            line = f"epoch: reset in-channel ({e['caps']}), repainted in {e['repaint_ms']:.0f} ms"
        elif e["reset"] is False:
            line = f"epoch: no in-channel reset ({e['caps']} confirmed, then drawing went on)"
        else:
            line = "epoch: no answer"
        out.append(line)
        if e.get("profile") and e.get("avc") is not None and e["profile"] != report.get("profile"):
            allowed = "the confirm allows AVC" if e["avc"] else "the confirm keeps AVC_DISABLED"
            out.append(f"{line}; asked as {e['profile']}: {allowed}")
    w = report.get("window")
    if isinstance(w, dict):
        line = f"window: {w['w']} frames unacknowledged"
        line += ", then the host waited" if w["stalled"] else f" in {w['held_ms']:.0f} ms, and the host didn't wait"
        out.append(line)
        out.append(line + (f", resumed in {w['resumed_ms']:.0f} ms" if w["resumed_ms"] is not None
                           else ", no frame after the release"))
    return out


record = json.loads(RECORD.read_text())
cells = {c["id"]: c for c in record["cells"]}
doc = DOC.read_text()
start, end = doc.index("\n## RDP desktops"), doc.index("\n## Keyboard and clipboard")
rdp = doc[start:end]

# --- the Tested hosts table ---------------------------------------------------------------------
rows = {}
for line in rdp.splitlines():
    cols = [c.strip() for c in line.strip().strip("|").split("|")]
    if line.startswith("| Windows Server ") or line.startswith("| GNOME Remote Desktop"):
        rows[cols[0]] = cols
CODEC_NAMES = {"clearcodec": "ClearCodec", "progressive": "Progressive", "uncompressed": "uncompressed",
               "planar": "Planar", "avc420": "AVC420", "avc444": "AVC444", "avc444v2": "AVC444v2"}
for year in ("2016", "2019", "2022", "2025"):
    plain, gpo = cells[f"server{year}"], cells[f"server{year}-gpo"]
    name = next((k for k in rows if k.startswith(f"Windows Server {year} ")), None)
    if not name:
        fail(f"Tested hosts has no row for Windows Server {year}")
        continue
    _, caps, text, video, readv, *_ = rows[name]
    build = plain["build"].split(".")[2]
    if f"({build})" not in name:
        fail(f"{name}: the record's build is {build}")
    want = {plain["probes"]["text"]["gfx"]["caps"], gpo["probes"]["text"]["gfx"]["caps"]}
    if want != {caps}:
        fail(f"{name}: GFX {caps}, but the record has {sorted(want)}")
    if ":" in text:  # the row names its codecs: then it names each one the record has
        for codec in plain["probes"]["text"]["gfx"]["codecs"]:
            if CODEC_NAMES[codec].lower() not in text.lower():
                fail(f"{name}: its Text column doesn't name {CODEC_NAMES[codec]}, which the record has")
    for codec in gpo["probes"]["video"]["gfx"]["codecs"]:
        if not re.search(rf"\b{CODEC_NAMES[codec]}\b", video):
            fail(f"{name}: its Video column doesn't name {CODEC_NAMES[codec]}, which the GPO cell sent")
    for other in ("AVC420", "AVC444", "AVC444v2"):
        sent = any(CODEC_NAMES[c] == other for c in gpo["probes"]["video"]["gfx"]["codecs"])
        if not sent and re.search(rf"\b{other}\b", video):
            fail(f"{name}: its Video column names {other}, which the GPO cell didn't send")
    resets = {c["probes"]["epoch"]["epoch"]["reset"] for c in (plain, gpo)}
    phrase = {None: "no answer", False: "no reset", True: "resets in-channel"}
    if len(resets) != 1 or phrase[next(iter(resets))] not in readv:
        fail(f"{name}: its re-advertise column is '{readv}', but the record's epoch.reset is {sorted(map(str, resets))}")
gnome = next((v for k, v in rows.items() if k.startswith("GNOME")), None)
if not gnome or gnome[1] != cells["gnome"]["probes"]["text"]["gfx"]["caps"]:
    fail("Tested hosts: GNOME's GFX version isn't the record's")
windows_w = {c["probes"]["window"]["window"]["w"] for c in record["cells"]
             if c["kind"] == "windows" and c.get("probes", {}).get("window")}
gnome_w = cells["gnome"]["probes"]["window"]["window"]["w"]
flat = " ".join(rdp.split())
m = re.search(r"Every Windows Server sends (\d+) frames unacknowledged.*?GNOME (\d+)\)", flat)
if not m:
    fail("the sentence under Tested hosts ('Every Windows Server sends N frames unacknowledged … GNOME M)') is missing")
elif {int(m[1])} != windows_w or int(m[2]) != gnome_w:
    fail(f"W under Tested hosts is {m[1]} and GNOME {m[2]}; the record has {sorted(windows_w)} and {gnome_w}")

# --- quoted probe output ------------------------------------------------------------------------
printed = set(LOCAL)
for c in record["cells"]:
    for report in (c.get("probes") or {}).values():
        if isinstance(report, dict):
            printed.update(lines_of(report))
quoted = [m[1].strip() for m in re.finditer(r"^[ \t]*# (.*)$", rdp, flags=re.M)]
prose = re.sub(r"^[ \t]*```.*?^[ \t]*```", "", rdp, flags=re.M | re.S)  # fences would pair backticks wrongly
quoted += [" ".join(m[1].split()) for m in re.finditer(r"`([^`]+)`", prose)]
KINDS = ("frames: ", "codecs: ", "h264: ", "commands: ", "epoch: ", "window: ")
seen = 0
for q in quoted:
    # Only whole lines with a number in them: a pattern such as `epoch: reset in-channel` is prose.
    if not q.startswith(KINDS) or not re.search(r"\d", q) or "…" in q:
        continue
    seen += 1
    if q not in printed:
        fail(f"the doc quotes `{q}`, which the probe printed for no cell of the record")
if seen < 6:
    fail(f"only {seen} quoted probe lines were found in the RDP part: the examples moved or changed shape")

# --- gfx.commands -------------------------------------------------------------------------------
row = next((ln for ln in rdp.splitlines() if ln.startswith("| `gfx.commands`")), "")
if not row:
    fail("the report's field table has no `gfx.commands` row")
counted = {k for c in record["cells"] for r in (c.get("probes") or {}).values() if isinstance(r, dict)
           for k in ((r.get("gfx") or {}).get("commands") or {})}
for k in sorted(counted):
    if f"`{k}`" not in row:
        fail(f"the `gfx.commands` row doesn't name `{k}`, which the record counted")

# --- the justfile's lines -----------------------------------------------------------------------
just = JUSTFILE.read_text()
for q in sorted(set(quoted)):
    if q.startswith(("rdp hosts: ", "rdp epochs: ")) and f'"{q}"' not in just and f"`{q}`" not in just:
        fail(f"the doc quotes `{q}`, which the justfile doesn't print")

if problems:
    for p in problems:
        print(f"FAIL: {p}")
    sys.exit(1)
print(f"ok: the Tested hosts table, {seen} quoted probe lines, gfx.commands and the dev-ssh lines agree with the record")
