#!/usr/bin/env python3
"""The parity table can't drift (`docs/guacamole-parity.md`).

    parity.py [TABLE]     checks the table (docs/guacamole-parity.md by default); exits 1 with each fault

Every row of the table's feature tables (a row whose second cell is an answer) is checked:

- The answer is one of `has`, `item` or `not planned`.
- A `has` row names at least one test, and each test it names exists:
  - `e2e:FILE:TITLE`: a test in `web/tests/e2e/FILE` whose title contains TITLE, not marked
    `.skip`, `.fixme` or `.fail`;
  - `unit:PATH:TITLE`: a web unit test (vitest) in PATH, from the repository's root, whose title
    contains TITLE, marked the same way;
  - `rust:NAME`: a Rust test function `NAME` under `crates/`, marked `#[test]` or `#[tokio::test]`
    and not `#[ignore]`d;
  - `check:NAME`: a check of the gate, as `tools/checks/discover.py` lists them (`app.live.api`,
    `16.rec.failclosed`).
- An `item` row names the work that will bring it: `item:#N`, a GitHub issue's number, or
  `item:ID`, a work item's id (lower-case words joined by hyphens). Only the reference's form is
  checked: whether the issue exists, and whether it is still open, isn't read here (this runs
  offline).
- A `not planned` row says why in its last cell.
- Every reference in a row is checked, whatever the row's answer.

The references are written in backticks in the row's last cell. The test titles in a spec are read
from its `test(` calls' first argument, a string literal; a title's words are matched as they are
written there.
"""

from __future__ import annotations

import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
ANSWERS = ("has", "item", "not planned")
REF = re.compile(r"`((?:e2e|unit|rust|check|item):[^`]+)`")
ITEM = re.compile(r"#[1-9]\d*|[a-z0-9]+(?:-[a-z0-9]+)+")  # an issue's number, or a work item's id


def rows(text: str) -> list[tuple[int, list[str]]]:
    """(line number, cells) of each table row whose second cell is an answer, or looks like one."""
    out = []
    for n, line in enumerate(text.splitlines(), 1):
        if not line.startswith("|") or re.match(r"^\|[\s:|-]+\|$", line):
            continue
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        if len(cells) < 3:
            continue
        answer = cells[1].strip("*").strip()
        if answer.lower() in ("answer", ""):
            continue
        out.append((n, cells))
    return out


def test_titles(path: Path) -> dict[str, bool]:
    """The titles of a spec's tests (each `test(` or `it(` call's first argument, a string literal),
    and whether each runs: `.skip`, `.fixme` and `.fail` don't show that a feature works."""
    src = path.read_text()
    pattern = r"(?<![\w.])(?:test|it)(?:\.(only|skip|fixme|fail))?\(\s*(['\"`])((?:\\.|(?!\2).)*)\2"
    titles: dict[str, bool] = {}
    for m in re.finditer(pattern, src, flags=re.S):
        title = re.sub(r"\\(.)", r"\1", m.group(3))
        titles[title] = titles.get(title, False) or m.group(1) in (None, "only")
    return titles


class World:
    """What the references are checked against, read once."""

    def __init__(self, root: Path):
        self.root = root
        self._checks: set[str] | None = None
        self._rust: dict[str, bool] | None = None

    def checks(self) -> set[str]:
        if self._checks is None:
            out = subprocess.run([sys.executable, "-I", str(self.root / "tools/checks/discover.py")],
                                 cwd=self.root, capture_output=True, text=True, check=True).stdout
            self._checks = {c["name"] for c in json.loads(out)["checks"]}
        return self._checks

    def rust_tests(self) -> dict[str, bool]:
        """Each Rust test function's name, and whether every one of that name runs (no #[ignore])."""
        if self._rust is None:
            self._rust = {}
            for path in (self.root / "crates").rglob("*.rs"):
                lines = path.read_text(errors="replace").splitlines()
                for i, line in enumerate(lines):
                    m = re.match(r"\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+(\w+)", line)
                    if not m:
                        continue
                    attrs, j = [], i - 1
                    while j >= 0 and (lines[j].strip().startswith("#[") or lines[j].strip().startswith("//")
                                      or lines[j].strip() == ""):
                        if lines[j].strip().startswith("#["):
                            attrs.append(lines[j].strip())
                        if lines[j].strip() == "":
                            break
                        j -= 1
                    if not any(re.match(r"#\[(?:tokio::)?test\b", a) for a in attrs):
                        continue
                    runs = not any(a.startswith("#[ignore") for a in attrs)
                    self._rust[m.group(1)] = self._rust.get(m.group(1), True) and runs
        return self._rust

    def item(self, ident: str) -> bool:
        """Whether an `item:` reference is written as one: an issue (`#N`) or a work item's id."""
        return ITEM.fullmatch(ident) is not None


def check_ref(world: World, ref: str) -> str | None:
    """None when the reference names a test that exists, else why not."""
    kind, _, rest = ref.partition(":")
    if kind in ("e2e", "unit"):
        file, sep, title = rest.partition(":")
        title = title.strip()
        if not sep or not title:
            return f"`{ref}` names no test title (`{kind}:FILE:TITLE`)"
        path = world.root / ("web/tests/e2e" if kind == "e2e" else "") / file
        if not path.is_file():
            return f"`{ref}`: no file {path.relative_to(world.root)}"
        found = [runs for t, runs in test_titles(path).items() if title in t]
        if not found:
            return f"`{ref}`: no test in {file} whose title contains {title!r}"
        if not any(found):
            return f"`{ref}`: the test in {file} whose title contains {title!r} is skipped"
        return None
    if kind == "rust":
        runs = world.rust_tests().get(rest.strip())
        if runs is None:
            return f"`{ref}`: no Rust test function {rest.strip()} under crates/"
        if not runs:
            return f"`{ref}`: the Rust test {rest.strip()} is #[ignore]d"
        return None
    if kind == "check":
        if rest.strip() not in world.checks():
            return f"`{ref}`: no check named {rest.strip()} (discover.py lists them)"
        return None
    return f"`{ref}` isn't a test (e2e:, unit:, rust: or check:)"


def check(text: str, world: World) -> tuple[list[str], list[str], dict[str, int]]:
    """(faults, notes, how many rows of each answer)."""
    faults, notes = [], []
    counts = {a: 0 for a in ANSWERS}
    for n, cells in rows(text):
        answer = cells[1].strip("*").strip().lower()
        where = cells[-1]
        refs = REF.findall(where)
        if answer not in ANSWERS:
            faults.append(f"line {n}: the answer {cells[1]!r} isn't one of {', '.join(ANSWERS)}")
            continue
        counts[answer] += 1
        tests = [r for r in refs if not r.startswith("item:")]
        items = [r for r in refs if r.startswith("item:")]
        if answer == "has" and not tests:
            faults.append(f"line {n}: a `has` row names no test ({cells[0]})")
        if answer == "item" and not items:
            faults.append(f"line {n}: an `item` row names no item (`item:ID`) ({cells[0]})")
        if answer == "not planned" and len(re.sub(r"[`*_\s.]", "", where)) < 10:
            faults.append(f"line {n}: a `not planned` row doesn't say why ({cells[0]})")
        # Every reference in a row is checked, whatever its answer: a test a `not planned` row
        # points to must exist too.
        for r in tests:
            why = check_ref(world, r)
            if why:
                faults.append(f"line {n}: {why}")
        for r in items:
            if not world.item(r.partition(":")[2].strip()):
                faults.append(f"line {n}: `{r}` names no item: `item:#N` (an issue) or `item:ID` (an id, as `some-work-item`)")
    return faults, notes, counts


def main(argv: list[str]) -> int:
    table = Path(argv[1]) if len(argv) > 1 else ROOT / "docs/guacamole-parity.md"
    faults, notes, counts = check(table.read_text(), World(ROOT))
    for note in notes:
        print(f"note: {note}")
    for fault in faults:
        print(f"FAIL: {fault}", file=sys.stderr)
    if not sum(counts.values()):
        print(f"FAIL: {table} has no rows", file=sys.stderr)
        return 1
    if faults:
        return 1
    print(f"ok: {sum(counts.values())} rows: " + ", ".join(f"{v} {k}" for k, v in counts.items()))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
