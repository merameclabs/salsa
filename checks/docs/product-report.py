#!/usr/bin/env python3
"""The Product milestone's report names its gate (`docs/reports/product.md`).

    product-report.py [REPORT]   checks the report (docs/reports/product.md by default); exits 1 with each fault

The milestone's gate highlights are each an automated check or test, and the report names each:

- Its section `## The gate` has a table with one row for each of the highlights in GATE below,
  its first cell the highlight's words (bold or not), and no row for anything else.
- Each row names at least one test or check in backticks, as the parity table names them
  (`check:NAME`, `e2e:FILE:TITLE`, `unit:PATH:TITLE`, `rust:NAME`), and each exists and isn't
  skipped: parity.py's `check_ref` decides.
- Every picture and relative link in the report is a file that exists.

So a test or check the gate leans on can't be renamed, removed or skipped without the report
being told, and a screenshot the report shows can't go missing.
"""

from __future__ import annotations

import importlib.machinery
import importlib.util
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
# The milestone's gate highlights, in the report's order.
GATE = [
    "The old page's files gone, and every test of theirs passing on the app",
    "The parity table's has rows each tied to a test",
    "The side-by-side report from a run in the lab",
    "The guides' screenshots fresh",
    "The quick start's time",
    "The product-rule checks still on",
]
REF = re.compile(r"`((?:e2e|unit|rust|check):[^`]+)`")
LINK = re.compile(r"\]\(([^)\s]+)\)")


def _parity():
    # Loaded by path: `python3 -I` puts no script's directory on sys.path.
    loader = importlib.machinery.SourceFileLoader("parity", str(HERE / "parity.py"))
    spec = importlib.util.spec_from_loader("parity", loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


parity = _parity()


def section(text: str, title: str) -> list[tuple[int, str]]:
    """(line number, line) of the section `## title`, up to the next `## `."""
    out, inside = [], False
    for n, line in enumerate(text.splitlines(), 1):
        if line.startswith("## "):
            inside = line[3:].strip() == title
            continue
        if inside:
            out.append((n, line))
    return out


def check(text: str, base: Path, world) -> list[str]:
    faults = []
    lines = section(text, "The gate")
    if not lines:
        return ["no section `## The gate`"]
    seen: dict[str, int] = {}
    for n, line in lines:
        if not line.startswith("|") or re.match(r"^\|[\s:|-]+\|$", line):
            continue
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        name = cells[0].strip("*").strip()
        if name.lower() in ("gate highlight", ""):
            continue
        if name not in GATE:
            faults.append(f"line {n}: {name!r} isn't one of the milestone's gate highlights")
            continue
        if name in seen:
            faults.append(f"line {n}: {name!r} has a row already, at line {seen[name]}")
            continue
        seen[name] = n
        refs = REF.findall(" ".join(cells[1:]))
        if not refs:
            faults.append(f"line {n}: {name!r} names no check or test")
        for r in refs:
            why = parity.check_ref(world, r)
            if why:
                faults.append(f"line {n}: {why}")
    for name in GATE:
        if name not in seen:
            faults.append(f"the gate has no row for {name!r}")
    for n, line in enumerate(text.splitlines(), 1):
        for target in LINK.findall(line):
            if re.match(r"^[a-z]+:", target) or target.startswith("#"):
                continue
            path = (base / target.split("#", 1)[0]).resolve()
            if not path.exists():
                faults.append(f"line {n}: {target} doesn't exist")
    return faults


def main(argv: list[str]) -> int:
    report = Path(argv[1]) if len(argv) > 1 else ROOT / "docs/reports/product.md"
    if not report.is_file():
        print(f"FAIL: no report {report}", file=sys.stderr)
        return 1
    faults = check(report.read_text(), report.parent, parity.World(ROOT))
    for fault in faults:
        print(f"FAIL: {fault}", file=sys.stderr)
    if faults:
        return 1
    print(f"ok: the report names each of the {len(GATE)} gate highlights' checks, and each exists")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
