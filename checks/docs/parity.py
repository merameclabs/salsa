#!/usr/bin/env python3
"""The parity table can't drift (`docs/guacamole-parity.md`).

    parity.py [TABLE]     checks the table (docs/guacamole-parity.md by default); exits 1 with each fault
    parity.py --write     rewrites the table's "At a glance" block from its rows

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

The table's "At a glance" block, between `<!-- glance:begin -->` and `<!-- glance:end -->`, counts
the rows of each section by answer. It must be what the rows render (`parity.py --write` rewrites
it): a row that changes its answer changes the count with it.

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


GLANCE_BEGIN, GLANCE_END = "<!-- glance:begin -->", "<!-- glance:end -->"
BAR = 10  # the cells of a section's bar


def rows(text: str) -> list[tuple[int, list[str]]]:
    """(line number, cells) of each table row whose second cell is an answer, or looks like one.
    The "At a glance" block's rows are counts, not features."""
    out = []
    glance = False
    for n, line in enumerate(text.splitlines(), 1):
        if line.strip() in (GLANCE_BEGIN, GLANCE_END):
            glance = line.strip() == GLANCE_BEGIN
            continue
        if glance or not line.startswith("|") or re.match(r"^\|[\s:|-]+\|$", line):
            continue
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        if len(cells) < 3:
            continue
        answer = cells[1].strip("*").strip()
        if answer.lower() in ("answer", ""):
            continue
        out.append((n, cells))
    return out


def anchor(heading: str) -> str:
    """A heading's anchor, as GitHub and the site make it."""
    return re.sub(r"[^a-z0-9 -]", "", heading.lower()).replace(" ", "-")


def sections(text: str) -> list[tuple[str, dict[str, int]]]:
    """Each section that has feature rows (a `##` or `###` heading), in order, with how many of
    its rows give each answer."""
    lines = text.splitlines()
    out: list[tuple[str, dict[str, int]]] = []
    for n, cells in rows(text):
        answer = cells[1].strip("*").strip().lower()
        if answer not in ANSWERS:
            continue
        heading = next((m.group(1).strip() for line in reversed(lines[:n]) if (m := re.match(r"^#{2,3} (.+)$", line))), "")
        if not out or out[-1][0] != heading:
            out.append((heading, {a: 0 for a in ANSWERS}))
        out[-1][1][answer] += 1
    return out


def render_glance(text: str) -> str:
    """The "At a glance" block: a line a section with its rows by answer and a bar of the share
    Salsa has, and the total."""
    found = sections(text)
    total = {a: sum(c[a] for _, c in found) for a in ANSWERS}

    def line(name: str, c: dict[str, int], bold: bool = False) -> str:
        n = sum(c.values())
        has = c["has"] / n if n else 0
        b = "**" if bold else ""
        bar = "█" * round(has * BAR) + "░" * (BAR - round(has * BAR))
        return f"| {name} | {b}{n}{b} | {b}{c['has']}{b} | {b}{c['item']}{b} | {b}{c['not planned']}{b} | `{bar}` {round(has * 100)} % |"
    out = ["| Where in Guacamole | Its features | Salsa has | Planned | Not planned | Share Salsa has |", "|---|--:|--:|--:|--:|---|"]
    out += [line(f"[{name}](#{anchor(name)})", c) for name, c in found]
    out.append(line("**All of it**", total, True))
    return "\n".join(out)


def glance_fault(text: str) -> str | None:
    """Why the table's "At a glance" block isn't its rows' counts; None when it is, or when the
    table has no block."""
    if GLANCE_BEGIN not in text and GLANCE_END not in text:
        return None
    if text.count(GLANCE_BEGIN) != 1 or text.count(GLANCE_END) != 1:
        return f"the table doesn't have {GLANCE_BEGIN} and {GLANCE_END} once each"
    have = text.split(GLANCE_BEGIN, 1)[1].split(GLANCE_END, 1)[0].strip("\n")
    return None if have == render_glance(text) else 'the "At a glance" block isn\'t what the rows count to (checks/docs/parity.py --write)'


def with_glance(text: str) -> str:
    head, rest = text.split(GLANCE_BEGIN, 1)
    return f"{head}{GLANCE_BEGIN}\n{render_glance(text)}\n{GLANCE_END}{rest.split(GLANCE_END, 1)[1]}"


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
    fault = glance_fault(text)
    if fault:
        faults.append(fault)
    return faults, notes, counts


def main(argv: list[str]) -> int:
    if argv[1:2] == ["--write"]:
        table = ROOT / "docs/guacamole-parity.md"
        table.write_text(with_glance(table.read_text()))
        print(f"wrote the At a glance block of {table.relative_to(ROOT)}")
        return 0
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
