#!/usr/bin/env python3
"""The embedder's guide's snippets are the example's code (the embed kit).

    python3 -I checks/embed/snippets.py [GUIDE]     (default docs/guides/embedding.md)

Every fenced code block in the guide comes right after a line `<!-- snippet: PATH -->`, PATH a
file of the repository, and is a run of that file's lines, whole and in order, as the file has
them once both are dedented alike. So the guide never shows code the example doesn't run: the
e2e tests that run the example (web/tests/e2e/embed-kit.spec.ts) run the guide's code.

It prints one line per snippet, `ok PATH (N lines)`, and exits 1 after naming each one that breaks
the rule: a block with no marker, a marker naming no file, or a block that isn't in its file.
"""

from __future__ import annotations

import re
import sys
import textwrap
from dataclasses import dataclass
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
MARKER = re.compile(r"^<!-- snippet: (\S+) -->$")
FENCE = re.compile(r"^(```+|~~~+)")


@dataclass
class Snippet:
    line: int  # the fence's line in the guide, from 1
    path: str | None  # the marker's PATH, None when the block has none
    text: list[str]


def snippets(guide: str) -> list[Snippet]:
    """The guide's fenced blocks, each with the marker on the line before its fence."""
    found: list[Snippet] = []
    lines = guide.split("\n")
    i = 0
    while i < len(lines):
        m = FENCE.match(lines[i].strip())
        if m is None:
            i += 1
            continue
        fence = m.group(1)
        before = lines[i - 1].strip() if i > 0 else ""
        marker = MARKER.match(before)
        start = i
        i += 1
        body: list[str] = []
        while i < len(lines) and not lines[i].strip().startswith(fence):
            body.append(lines[i])
            i += 1
        i += 1  # the closing fence
        found.append(Snippet(start + 1, marker.group(1) if marker else None, body))
    return found


def dedented(lines: list[str]) -> list[str]:
    return textwrap.dedent("\n".join(lines)).split("\n")


def contains(source: list[str], block: list[str]) -> bool:
    """Whether `block` is a run of `source`'s lines, once each is dedented alike."""
    want = dedented(block)
    n = len(want)
    if n == 0:
        return False
    first = want[0].strip()
    for start in range(len(source) - n + 1):
        if source[start].strip() != first:
            continue
        if dedented(source[start : start + n]) == want:
            return True
    return False


def check(guide_path: Path, root: Path = REPO) -> list[str]:
    """The problems with the guide's snippets, after printing each that holds."""
    problems: list[str] = []
    found = snippets(guide_path.read_text(encoding="utf-8"))
    if not found:
        problems.append(f"{guide_path}: no snippet at all")
    for s in found:
        where = f"{guide_path.name}:{s.line}"
        if s.path is None:
            problems.append(f"{where}: a code block with no '<!-- snippet: PATH -->' line before it")
            continue
        source = root / s.path
        if not source.is_file():
            problems.append(f"{where}: the snippet names {s.path}, which isn't a file")
            continue
        if not contains(source.read_text(encoding="utf-8").split("\n"), s.text):
            problems.append(f"{where}: the snippet isn't in {s.path} as it is there (whole lines, in order)")
            continue
        print(f"ok {s.path} ({len(s.text)} lines)")
    return problems


def main() -> int:
    guide = Path(sys.argv[1]) if len(sys.argv) > 1 else REPO / "docs/guides/embedding.md"
    problems = check(guide)
    for p in problems:
        print(f"FAIL {p}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
