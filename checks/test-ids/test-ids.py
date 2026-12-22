#!/usr/bin/env python3
"""Every test id a web test looks for is one the web code still has.

The e2e suite and the demo walk run whole only on main, so a test id renamed in the app
(`app-target-NAME` → `salsa-target-NAME`) broke the spec files nobody edited only there, a day
later (a regression seen once). This reads each test file's `getByTestId('…')`,
`` getByTestId(`…-${…}`) `` and `[data-testid="…"]`, and fails naming the ids that no source under
web/ (outside the tests, node_modules and builds) has.

An id is there when the source has it quoted whole, or builds it: a template whose start is the
id's first two or more parts (`` `app-details-${key}` `` makes `app-details-transport`), or a
quoted id that is such a start (a component given `app-prefs-sound` names its choices
`app-prefs-sound-on`…). One part is not enough: `` `app-${x}` `` would make any id. A test's own
ids (`dataset.testid = '…'`, `data-testid="…"` in the page it writes) count for that file.

    python3 -I checks/test-ids/test-ids.py [FILE…]   # default: web/tests/**/*.ts
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WEB = ROOT / "web"
SKIP = {"node_modules", "dist", "tests", "test-results"}
SOURCE_SUFFIXES = {".ts", ".tsx", ".js", ".mjs", ".html", ".py"}

QUOTED = re.compile(r"""['"`]([a-z][a-z0-9-]*)['"`]""")
# A JavaScript template's start, or a Python f-string's (web/examples' servers write pages).
TEMPLATE = re.compile(r"""`([a-z][a-z0-9-]*-)\$\{|data-testid=\\?["']([a-z][a-z0-9-]*-)\{""")
# What a test looks for: getByTestId('id'), getByTestId(`prefix-${…}`), [data-testid="id"],
# [data-testid^="prefix"] (a prefix by its operator).
LOOKS_FOR = re.compile(
    r"""getByTestId\(\s*(['"`])([a-z][a-z0-9-]*)(\$\{)?"""
    r"""|data-testid(\^?)=\\?['"]([a-z][a-z0-9-]*)"""
)
# What a test sets on a page of its own: an attribute of its markup, not a selector's `[data-testid=`.
SETS = re.compile(r"""(?:dataset\.testid\s*=\s*|(?<!\[)data-testid=\\?)['"`]([a-z][a-z0-9-]*)['"`]""")


class Known:
    def __init__(self, text: str):
        self.quoted = set(QUOTED.findall(text))
        self.templates = {js or py for js, py in TEMPLATE.findall(text)}

    def has(self, test_id: str) -> bool:
        if test_id in self.quoted:
            return True
        parts = test_id.split("-")
        for n in range(2, len(parts)):
            start = "-".join(parts[:n])
            if start + "-" in self.templates or start in self.quoted:
                return True
        return False

    def has_prefix(self, prefix: str) -> bool:
        """`prefix` (ending in -) starts an id the source has or builds."""
        if prefix in self.templates or any(q.startswith(prefix) for q in self.quoted):
            return True
        return self.has(prefix + "x")


def sources(web: Path = WEB) -> str:
    return "\n".join(
        p.read_text(errors="replace")
        for p in sorted(web.rglob("*"))
        if p.is_file()
        and p.suffix in SOURCE_SUFFIXES
        and not SKIP & set(p.relative_to(web).parts)
        and not p.name.endswith(".test.ts")
    )


def missing(test_text: str, known: Known) -> list[str]:
    """The ids `test_text` looks for that `known` lacks; a prefix is shown ending in `-${`."""
    own = Known("\n".join(f"'{i}'" for i in SETS.findall(test_text)))
    out = set()
    for m in LOOKS_FOR.finditer(test_text):
        _, literal, built, caret, attr = m.groups()
        test_id, prefix = (literal, bool(built)) if literal is not None else (attr, bool(caret))
        if prefix:
            ok = known.has_prefix(test_id) or own.has_prefix(test_id)
        else:
            ok = known.has(test_id) or own.has(test_id)
        if not ok:
            out.add(test_id + ("${" if built else ""))
    return sorted(out)


def main(argv: list[str]) -> int:
    files = [Path(a) for a in argv] or sorted(p for p in (WEB / "tests").rglob("*.ts") if "node_modules" not in p.parts)
    known = Known(sources())
    faults = []
    for f in files:
        for test_id in missing(f.read_text(), known):
            faults.append(f"{f.resolve().relative_to(ROOT) if f.resolve().is_relative_to(ROOT) else f}: {test_id}")
    if faults:
        print("FAIL: test ids the tests look for that no source under web/ has (renamed or gone?):")
        for line in faults:
            print(f"  {line}")
        return 1
    print(f"ok: every test id {len(files)} test files look for is in web/'s sources")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
