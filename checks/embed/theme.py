#!/usr/bin/env python3
"""The embedder's guide lists every custom property an element reads.

    python3 -I checks/embed/theme.py [GUIDE]     (default docs/guides/embedding.md)

What an element reads is every `--salsa-NAME` written in the packages whose code runs in the
elements' shadow roots (web/packages/elements/src and web/packages/client/src, tests aside), in
code, style or comment alike. What the guide lists is the first cell of each row of the tables in
its section `## Theming`, `` `--salsa-NAME` ``. Each name read must be listed, and each listed
must be read, so a host's theme never sets a property nothing reads, and no element reads one a
host can't find.

It prints `ok NAME` for each property in both, and exits 1 after naming each in only one.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
SOURCES = ("web/packages/elements/src", "web/packages/client/src")
# A whole name: not a prefix (`--salsa-terminal-*`, `--salsa-terminal-${name}`).
NAME = re.compile(r"--salsa-[a-z0-9]+(?:-[a-z0-9]+)*(?![-a-z0-9*$])")
ROW = re.compile(r"^\|\s*`(--salsa-[a-z0-9-]+)`\s*\|")
SECTION = "## Theming"


def read(root: Path = REPO) -> dict[str, str]:
    """Each property the elements' code names, and the first file that names it."""
    found: dict[str, str] = {}
    for top in SOURCES:
        for path in sorted((root / top).rglob("*.ts")):
            if path.name.endswith(".test.ts"):
                continue
            for name in NAME.findall(path.read_text(encoding="utf-8")):
                found.setdefault(name, str(path.relative_to(root)))
    return found


def listed(guide: str) -> list[str]:
    """The properties the guide's `## Theming` section lists in its tables, in order."""
    names: list[str] = []
    inside = False
    for line in guide.split("\n"):
        if line.startswith("## "):
            inside = line.strip() == SECTION
            continue
        m = ROW.match(line.strip()) if inside else None
        if m is not None:
            names.append(m.group(1))
    return names


def check(guide_path: Path, root: Path = REPO) -> list[str]:
    """The problems, after printing each property that holds."""
    problems: list[str] = []
    names = listed(guide_path.read_text(encoding="utf-8"))
    if not names:
        problems.append(f"{guide_path.name}: no section '{SECTION}' listing properties in a table")
    reads = read(root)
    for name, where in reads.items():
        if name not in names:
            problems.append(f"{where} reads {name}, which {guide_path.name} doesn't list under '{SECTION}'")
    for name in dict.fromkeys(names):
        if name not in reads:
            problems.append(f"{guide_path.name} lists {name}, which no element reads")
        else:
            print(f"ok {name}")
    return problems


def main() -> int:
    guide = Path(sys.argv[1]) if len(sys.argv) > 1 else REPO / "docs/guides/embedding.md"
    problems = check(guide)
    for p in problems:
        print(f"FAIL {p}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
