#!/usr/bin/env python3
"""A Rust test that a doc names by its crate is in that crate.

    named-tests.py          checks every such name; prints what is wrong and exits 1
    named-tests.py paths    the files it reads (gates.toml's `reads`, which map.lint holds to the
                            line's areas)

A person runs `cargo test -p CRATE … NAME` as a doc writes it. When the test has moved to another
crate, cargo runs none and passes (`running 0 tests … ok`), so the person confirms a test that
never ran (gfx.rs moved from salsa-dev to salsa-devkit, and a command that named salsa-dev would
have). So:

- each `cargo test` or `cargo nextest run` written with `-p CRATE` (`--package`), and a filter,
  has a test function whose name holds that filter in CRATE (in its `src/` with `--lib`, in
  `tests/BIN.rs` with `--test BIN`), and CRATE is a crate here;
- a name written as CRATE's (`` `CRATE`'s `NAME` ``, NAME in snake case) is in CRATE's sources.

What it reads: the living docs (the *.md and *.sh files under docs/, the top's *.md, and the *.md
files under crates/, vendor/ and testdata/). The reports in docs/reports/ are records of what
was, and name crates as they were then: it skips them.
"""

from __future__ import annotations

import re
import subprocess
import sys
import tomllib
from functools import cache
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
RECORDS = re.compile(r"^docs/reports/")

# A command as a doc writes it: up to the end of its code span, its line or its shell statement.
COMMAND = re.compile(r"cargo\s+(?:\+\S+\s+)?(test|nextest\s+run)\b([^`\n;|&)\"]*)")
# Flags whose value is the next word.
VALUED = {"-p", "--package", "--features", "-F", "--test", "--bin", "--example", "--bench", "--profile",
          "-j", "--jobs", "--target", "--target-dir", "--manifest-path", "-E", "--filterset", "--filter-expr",
          "--message-format", "--test-threads", "--exclude", "--retries", "--color", "--cargo-profile",
          "--skip", "-Z", "--config", "--partition", "--run-ignored"}
PROSE = re.compile(r"`([a-z][a-z0-9-]+)`'s `([a-z][a-z0-9]*(?:_[a-z0-9]+)+)`")


def paths() -> list[str]:
    out = subprocess.run(["git", "ls-files", "-z", "--", "docs", "*.md", "crates/**/*.md", "vendor/**/*.md",
                          "testdata/**/*.md", ":(glob)docs/**"],
                         cwd=ROOT, capture_output=True, text=True, check=True).stdout
    files = sorted({p for p in out.split("\0") if p})
    keep = []
    for p in files:
        if RECORDS.search(p) or not (p.endswith((".md", ".sh"))):
            continue
        if "/" in p and not p.startswith(("docs/", "crates/", "vendor/", "testdata/")):
            continue
        keep.append(p)
    return keep


@cache
def crates() -> dict[str, Path]:
    out = {}
    for manifest in [*ROOT.glob("crates/*/Cargo.toml"), *ROOT.glob("vendor/*/Cargo.toml")]:
        name = tomllib.loads(manifest.read_text()).get("package", {}).get("name")
        if name:
            out[name] = manifest.parent
    return out


@cache
def sources(crate: str, part: str) -> str:
    """The Rust a crate's tests are in: all of it, its library's (`src`), or one test binary's."""
    root = crates()[crate]
    if part == "all":
        files = [*root.glob("src/**/*.rs"), *root.glob("tests/**/*.rs")]
    elif part == "src":
        files = list(root.glob("src/**/*.rs"))
    else:
        files = [*root.glob(f"tests/{part}.rs"), *root.glob(f"tests/{part}/**/*.rs")]
    return "\n".join(f.read_text(errors="replace") for f in sorted(files))


def words(args: str) -> list[str]:
    return [w.strip("'\\") for w in args.split()]


def check_command(where: str, kind: str, args: str) -> list[str]:
    ws, crate, part, filters, after = words(args), None, "all", [], False
    i = 0
    while i < len(ws):
        w = ws[i]
        if w == "--":
            after = True
        elif w in VALUED and i + 1 < len(ws):
            value = ws[i + 1]
            if w in ("-p", "--package"):
                crate = value
            elif w == "--test":
                part = value
            i += 1
        elif w.startswith("--package="):
            crate = w.split("=", 1)[1]
        elif re.fullmatch(r"-p[a-z][\w-]*", w):
            crate = w[2:]
        elif w == "--lib":
            part = "src"
        elif w.startswith("-") or "=" in w or "$" in w or "<" in w or "…" in w or not w:
            pass
        elif not after or kind == "test":
            filters.append(w)
        i += 1
    if crate is None or not filters:
        return []
    if crate not in crates():
        return [f"{where}: `cargo {kind} -p {crate}` names no crate here"]
    text = sources(crate, part)
    if not text:
        return [f"{where}: `cargo {kind} -p {crate}` names {part}, which {crate} doesn't have"]
    out = []
    for f in filters:
        if not re.search(r"\bfn\s+\w*" + re.escape(f) + r"\w*\s*[<(]", text):
            where_in = "" if part == "all" else f" ({'its library' if part == 'src' else f'tests/{part}.rs'})"
            others = [c for c in sorted(crates()) if c != crate and re.search(r"\bfn\s+\w*" + re.escape(f), sources(c, "all"))]
            hint = f": it is {', '.join(others)}'s now" if others else ""
            out.append(f"{where}: `cargo {kind} -p {crate}` runs no test named `{f}` in {crate}{where_in}, so it "
                       f"would run nothing and pass{hint}")
    return out


def check_prose(where: str, crate: str, name: str) -> list[str]:
    if crate not in crates() or re.search(r"\b" + re.escape(name) + r"\b", sources(crate, "all")):
        return []
    others = [c for c in sorted(crates()) if c != crate and re.search(r"\b" + re.escape(name) + r"\b", sources(c, "all"))]
    hint = f": it is {', '.join(others)}'s now" if others else ""
    return [f"{where}: calls `{name}` {crate}'s, and {crate} has no `{name}`{hint}"]


def main() -> int:
    if sys.argv[1:] == ["paths"]:
        print("\n".join(paths()))
        return 0
    problems, seen = [], 0
    for p in paths():
        for n, line in enumerate((ROOT / p).read_text(errors="replace").splitlines(), 1):
            text = line.replace("\\`", "`")
            for m in COMMAND.finditer(text):
                seen += 1
                problems += check_command(f"{p}:{n}", re.sub(r"\s+", " ", m[1]), m[2])
            for m in PROSE.finditer(text):
                seen += 1
                problems += check_prose(f"{p}:{n}", m[1], m[2])
    if problems:
        print("\n".join(f"FAIL: {x}" for x in problems), file=sys.stderr)
        return 1
    print(f"ok: {seen} tests named by their crate in {len(paths())} files, each in its crate")
    return 0


if __name__ == "__main__":
    sys.exit(main())
