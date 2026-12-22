#!/usr/bin/env python3
"""The vision report check (32.vision.report). Run with `python3 -I` from the repository root.
docs/reports/vision.md is the milestone's record, so the item names are fixed here.

- Its heading lines, in order; under each of the four items and M1, the two subsections, in order.
- `**Measured at:** `SHA`` names a commit of this repository that HEAD contains, or one recorded
  from before the repository was published.

Prints `ok: …`, or every problem as a `FAIL: …` line and exits 1.
"""

import os
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(os.environ.get("REPO_ROOT") or ".").resolve()
REPORT = ROOT / "docs" / "reports" / "vision.md"

ITEMS = [
    "## 1. Remote machines in the browser",
    "## 2. It feels local",
    "## 3. Agents as first-class users",
    "## 4. A person directs and takes over",
    "## M1: identity, policy, recording and sandboxing",
]
HEADINGS = ["# Vision milestone report", "## Summary", *ITEMS, "## How this report was made"]
SUBS = ["### Works now", "### Measured"]

problems = []


def problem(message):
    problems.append(message)


def git(*args):
    return subprocess.run(["git", "-C", str(ROOT), *args], capture_output=True, text=True, stdin=subprocess.DEVNULL)


def prose(text):
    fenced = False
    for line in text.splitlines():
        if re.match(r"^\s*(```|~~~)", line):
            fenced = not fenced
            continue
        if not fenced:
            yield line


def sections(lines):
    """Each `## ` heading line to the lines under it, up to the next `## ` or `# `."""
    out, current = {}, None
    for line in lines:
        if line.startswith("## ") or line.startswith("# "):
            current = line
            out[current] = []
        elif current is not None:
            out[current].append(line)
    return out


def main():
    try:
        text = REPORT.read_text(encoding="utf-8")
    except OSError as e:
        print(f"FAIL: docs/reports/vision.md: {e.strerror}", file=sys.stderr)
        sys.exit(1)
    lines = list(prose(text))

    seen = 0
    for h in HEADINGS:
        try:
            seen = lines.index(h, seen) + 1
        except ValueError:
            problem(f"no heading line {h!r}" + (" after the headings before it" if h in lines else ""))

    m = re.search(r"^\*\*Measured at:\*\* `([0-9a-f]{7,40})`", text, re.M)
    sha = None
    if not m:
        problem("no '**Measured at:** `SHA`' line")
    else:
        r = git("rev-parse", "--verify", "--quiet", m.group(1) + "^{commit}")
        if r.returncode != 0:
            # Not here: one of the history before the repository was published, or none at all.
            if subprocess.run([sys.executable, "-I", str(ROOT / "tools/checks/recorded_commit.py"), m.group(1)],
                              capture_output=True).returncode != 0:
                problem(f"Measured at names {m.group(1)}, which isn't a commit of this repository")
            else:
                sha = m.group(1)
        else:
            sha = r.stdout.strip()
            if git("merge-base", "--is-ancestor", sha, "HEAD").returncode != 0:
                problem(f"Measured at names {m.group(1)}, which HEAD doesn't contain")

    by_heading = sections(lines)
    for item in ITEMS:
        body = by_heading.get(item)
        if body is None:
            continue
        pos = 0
        for sub in SUBS:
            try:
                pos = body.index(sub, pos) + 1
            except ValueError:
                problem(f"{item[3:]}: no {sub!r}" + (" after the subsections before it" if sub in body else ""))

    if problems:
        for p in problems:
            print(f"FAIL: docs/reports/vision.md: {p}", file=sys.stderr)
        sys.exit(1)
    print(f"ok: docs/reports/vision.md has every section, measured at {sha[:12] if sha else '?'}")


if __name__ == "__main__":
    main()
