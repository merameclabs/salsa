#!/usr/bin/env python3
"""The M2 report check (42.m2.report). Run with `python3 -I` from the repository root.

docs/reports/m2.md is the milestone's record:
- its heading lines, in order; `### Evidence` and `### Decision` under S1, S2, S5 and S7;
- `**Measured at:** `SHA`` names a commit HEAD contains;
- each `### Decision` has its `**Chosen:**`, `**Fallback:**` and `**Why:**` lines;
- `## M2's scope` names each of PLAN's M2 items;
- `## Targets` has a row for T1, T2, T4, T5, T5f, T7 and T8;
- `## The interop matrix` has a table row for each cell of docs/reports/m2-interop.json, its id in
  the first column and its status in the second, as the record has them.

Prints `ok: …`, or every problem as a `FAIL: …` line and exits 1.
"""

import json
import os
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(os.environ.get("REPO_ROOT") or ".").resolve()
REPORT = ROOT / "docs" / "reports" / "m2.md"
INTEROP = ROOT / "docs" / "reports" / "m2-interop.json"

HEADINGS = [
    "# M2 milestone report",
    "## Summary",
    "## M2's scope",
    "## S1: the GFX relay on real hosts",
    "### Evidence",
    "### Decision",
    "## S2: the client",
    "### Evidence",
    "### Decision",
    "## S3: transport",
    "## S5: the keyboard",
    "### Evidence",
    "### Decision",
    "## S6: credentials",
    "## S7: density",
    "### Evidence",
    "### Decision",
    "## Targets",
    "## The interop matrix",
    "## Known issues",
    "## How this report was made",
]
SCOPE = ["lean", "full", "Text", "Video", "GFX relay", "V stream", "Kerberos", "clipboard", "audio",
         "HiDPI", "licensing", "redirection", "audit track", "playback"]
TARGETS = ["T1", "T2", "T4", "T5", "T5f", "T7", "T8"]

problems = []


def problem(message):
    problems.append(message)


def recorded_commit(sha):
    """Passes (returncode 0) for a commit HEAD contains, and for one of the history before the
    repository was published, which checks/pre-publication-commits.txt lists."""
    return subprocess.run([sys.executable, "-I", str(ROOT / "tools/checks/recorded_commit.py"), "--repo", str(ROOT), sha],
                          capture_output=True, text=True, stdin=subprocess.DEVNULL)


def prose(text):
    fenced = False
    for line in text.splitlines():
        if re.match(r"^\s*(```|~~~)", line):
            fenced = not fenced
            continue
        if not fenced:
            yield line


if not REPORT.is_file():
    print(f"FAIL: {REPORT.relative_to(ROOT)} is missing")
    sys.exit(1)
text = REPORT.read_text()
lines = list(prose(text))

# --- The headings, in order -------------------------------------------------------------------------------
found = [line.rstrip() for line in lines if re.match(r"^#{1,3} ", line)]
if found != HEADINGS:
    problem("the headings aren't the report's fixed ones, in order:\n  want " + " | ".join(HEADINGS)
            + "\n  have " + " | ".join(found))


def section(title, level=2):
    """The lines under the first heading `title`, to the next heading of its level or higher."""
    out, inside = [], False
    for line in lines:
        m = re.match(r"^(#{1,3}) ", line)
        if m and line.rstrip() == title:
            inside = True
            continue
        if inside and m and len(m.group(1)) <= level:
            break
        if inside:
            out.append(line)
    return out


# --- Measured at ------------------------------------------------------------------------------------------
m = re.search(r"^\*\*Measured at:\*\* `([0-9a-f]{40})`", text, re.M)
if not m:
    problem("no `**Measured at:** `SHA`` line with a 40-hex commit")
elif recorded_commit(m.group(1)).returncode != 0:
    problem(f"Measured at {m.group(1)} isn't a commit HEAD contains")

# --- The decisions ----------------------------------------------------------------------------------------
for spike in ("## S1: the GFX relay on real hosts", "## S2: the client", "## S5: the keyboard",
              "## S7: density"):
    body = section(spike)
    decision, inside = [], False
    for line in body:
        if line.rstrip() == "### Decision":
            inside = True
            continue
        if inside and line.startswith("### "):
            break
        if inside:
            decision.append(line)
    joined = "\n".join(decision)
    for label in ("**Chosen:**", "**Fallback:**", "**Why:**"):
        if label not in joined:
            problem(f"{spike}'s Decision has no {label} line")

# --- Scope and targets ------------------------------------------------------------------------------------
scope = "\n".join(section("## M2's scope"))
for item in SCOPE:
    if item.lower() not in scope.lower():
        problem(f"## M2's scope doesn't name {item!r}")
target_rows = [line for line in section("## Targets") if line.startswith("|")]
for t in TARGETS:
    if not any(re.match(rf"^\|\s*{t}\s*\|", row) for row in target_rows):
        problem(f"## Targets has no row for {t}")

# --- The matrix's table against the record ----------------------------------------------------------------
try:
    cells = json.loads(INTEROP.read_text())["cells"]
except (OSError, ValueError, KeyError, TypeError) as e:
    problem(f"{INTEROP.relative_to(ROOT)} can't be read: {e}")
    cells = []
rows = {}
for row in section("## The interop matrix"):
    if not row.startswith("|"):
        continue
    cols = [c.strip().strip("`") for c in row.strip().strip("|").split("|")]
    if len(cols) >= 2:
        rows[cols[0]] = cols[1]
for c in cells:
    if not isinstance(c, dict) or "id" not in c:
        continue
    if c["id"] not in rows:
        problem(f"## The interop matrix has no row for cell {c['id']}")
    elif rows[c["id"]] != c.get("status"):
        problem(f"## The interop matrix says {c['id']} is {rows[c['id']]!r}; the record says {c.get('status')!r}")

if problems:
    for p in problems:
        print(f"FAIL: {p}")
    sys.exit(1)
print(f"ok: docs/reports/m2.md has its sections, its decisions, and the matrix's {len(cells)} cells")
