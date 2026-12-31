#!/usr/bin/env python3
"""The guides' pictures are taken by the tests.

    python3 -I checks/embed/shots.py [GUIDE...]     (default every docs/guides/*.md)

A guide names a picture as `![what it shows](images/NAME.png)`. Each is a file in the guide's
`images/` directory, and a test under web/tests/e2e/ takes it: it calls `guideShot(…, 'NAME.png')`
(web/tests/e2e/embed-shots.ts), which `just guide-shots` writes there. A picture that no test takes
would go stale unseen, so it fails, as a picture that isn't there does. (That a picture a test
takes is still what the app shows is the test's own check: guideShot compares them.)
docs/development.md ("The guides' pictures") describes the mechanism.

It prints one line per picture, `ok NAME (TEST)`, and exits 1 after naming each that breaks the rule.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
PICTURE = re.compile(r"!\[[^\]]*\]\((images/[^)\s]+)\)")
TAKEN = re.compile(r"""guideShot\([^;]*?['"]([a-z0-9-]+\.png)['"]\s*[,)]""", re.S)
# Code spans: a picture named inside one (a guide saying how to name pictures) is an example.
CODE = re.compile(r"`[^`]*`")


def taken(tests: Path) -> dict[str, str]:
    """The pictures the tests take: each name, and the first test file that takes it."""
    found: dict[str, str] = {}
    for f in sorted(tests.glob("*.ts")):
        for name in TAKEN.findall(f.read_text(encoding="utf-8")):
            found.setdefault(name, f.name)
    return found


def check(guide: Path, tests: Path) -> list[str]:
    problems: list[str] = []
    by = taken(tests)
    for i, line in enumerate(guide.read_text(encoding="utf-8").split("\n"), 1):
        for ref in PICTURE.findall(CODE.sub("", line)):
            where = f"{guide.name}:{i}"
            name = ref.removeprefix("images/")
            if not (guide.parent / ref).is_file():
                problems.append(f"{where}: {ref} isn't a file (just guide-shots takes the pictures)")
            elif name not in by:
                problems.append(f"{where}: no test under {tests} takes {name} (guideShot(…, '{name}'))")
            else:
                print(f"ok {name} ({by[name]})")
    return problems


def main() -> int:
    guides = [Path(a) for a in sys.argv[1:]] or sorted((REPO / "docs/guides").glob("*.md"))
    problems = [p for g in guides for p in check(g, REPO / "web/tests/e2e")]
    for p in problems:
        print(f"FAIL {p}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
