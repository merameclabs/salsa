#!/usr/bin/env python3
"""No store version is written by number after store.rs's `NUMBERED` (store.versions).

    versions.py          # check the checkout: exit 1, naming each fault
    versions.py paths    # every path it reads, for map.lint

A migration's version is its place in store.rs's `MIGRATIONS`, which the runner writes. Changes
built side by side used to each take the next number by hand (its constant, its `PRAGMA
user_version`, the tests that lower a store to the one before), and the second to merge
renumbered all of it. Now a migration added after `NUMBERED` is `migration!("NAME")`, and a test
or a check asks for its version by name. This refuses, with no build:

1. A migration named by its number after `NUMBERED`: `SCHEMA_VN` anywhere under crates/.
2. A named migration's SQL (`store/migrations/*.sql`) that writes a version: `user_version`, or
   Postgres's version table (`salsa_schema`).
3. A test (crates/) or a gate line (checks/) that writes or pins a version after `NUMBERED` by
   number, in the shapes a version is written in: `user_version = N`, `salsa_schema … version =
   N`, `MIGRATIONS[..N]`, `sqlite_at(…, N)`, `set_version(N)`, `.version().unwrap(), N`, `schema
   version N`. Those up to `NUMBERED` are the old migrations' and never move.
"""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
STORE = "crates/salsa-control/src/store.rs"
MIGRATIONS_DIR = "crates/salsa-control/src/store/migrations/"
ME = {"checks/store/versions.py", "checks/store/test_versions.py"}
# Where a version is written by number: each pattern's group is the number.
PINS = [
    re.compile(r"user_version\s*=\s*(\d+)"),
    re.compile(r"salsa_schema\b[^;\n]*?\bversion\s*=\s*(\d+)"),
    re.compile(r"MIGRATIONS\s*\[\s*(?:\.\.=?\s*)?(\d+)"),
    re.compile(r"sqlite_at\([^;\n]*?,\s*(\d+)\s*\)"),
    re.compile(r"set_version\(\s*(\d+)\s*\)"),
    re.compile(r"\.version\(\)(?:\.unwrap\(\)|\?)\s*,\s*(\d+)\s*\)"),
    re.compile(r"schema version (\d+)"),
]


def tracked(root: Path) -> list[str]:
    """The text files it reads: crates/'s Rust and SQL, and the area gates' scripts under checks/
    (less its own, and not the numbered gates', checks/NN-*, which set a store's version by number
    to show a store from a later Salsa refused), tracked or new and not ignored."""
    out = subprocess.run(
        ["git", "-C", str(root), "ls-files", "--cached", "--others", "--exclude-standard", "--", "crates", "checks"],
        capture_output=True, text=True, check=True).stdout
    return sorted(p for p in out.splitlines()
                  if (root / p).is_file() and p not in ME and not re.match(r"checks/\d\d-", p)
                  and (p.startswith("checks/") or p.endswith((".rs", ".sql"))))


def names(store: str) -> tuple[int, list[str]]:
    """store.rs's `NUMBERED`, and the name of each migration after it, in order."""
    numbered = re.search(r"const NUMBERED: usize = (\d+);", store)
    if not numbered:
        raise ValueError(f"{STORE}: no `const NUMBERED: usize = N;`")
    listed = re.search(r"const MIGRATIONS: &\[&str\] = &\[(.*?)\n\];", store, re.S)
    if not listed:
        raise ValueError(f"{STORE}: no `const MIGRATIONS: &[&str] = &[...]`")
    return int(numbered[1]), re.findall(r'migration!\(\s*"([^"]*)"\s*\)', re.sub(r"//[^\n]*", "", listed[1]))


def faults(files: dict[str, str]) -> list[str]:
    numbered, named = names(files.get(STORE, ""))

    def ask(n: int) -> str:
        if n - numbered - 1 < len(named):
            name = named[n - numbered - 1]
            return (f'it is migration "{name}"\'s: ask for it by name, store::version_of("{name}") in Rust, '
                    f"`tools/checks/schema_version.py --of {name}` in a check (less 1 for the store just before it)")
        return "for a version this build doesn't know, write SCHEMA_VERSION + 1 (or the helper's output + 1)"

    out = []
    for path, text in sorted(files.items()):
        if path.startswith(MIGRATIONS_DIR) and path.endswith(".sql"):
            for number, line in enumerate(text.splitlines(), 1):
                if re.search(r"user_version|salsa_schema", line):
                    out.append(f"{path}:{number}: a migration writes its own version: {line.strip()[:100]}\n"
                               "    the runner writes each one's place in MIGRATIONS: take the line out")
            continue
        for number, line in enumerate(text.splitlines(), 1):
            if path.startswith("crates/"):
                for m in re.finditer(r"\bSCHEMA_V(\d+)\b", line):
                    if int(m[1]) > numbered:
                        out.append(f"{path}:{number}: a migration named by its number, SCHEMA_V{m[1]}, after "
                                   f"NUMBERED ({numbered})\n"
                                   f'    a new migration is migration!("NAME"), named by what it adds: {STORE}\'s head')
            for pin in PINS:
                for m in pin.finditer(line):
                    n = int(m[1])
                    if n > numbered:
                        out.append(f"{path}:{number}: store version {n} by number ({m[0]}): another branch's "
                                   f"migration can take {n} first\n    {ask(n)}")
    return out


def main(argv: list[str]) -> int:
    paths = tracked(ROOT)
    if argv == ["paths"]:
        print("\n".join(paths))
        return 0
    if argv:
        print(__doc__.strip(), file=sys.stderr)
        return 2
    files = {p: (ROOT / p).read_text(errors="replace") for p in paths}
    try:
        found = faults(files)
    except ValueError as e:
        found = [str(e)]
    for fault in found:
        print(f"FAIL: {fault}", file=sys.stderr)
    if found:
        return 1
    numbered, named = names(files[STORE])
    print(f"ok: {len(files)} files under crates/ and checks/ write no store version after {numbered} by number; "
          f"{len(named)} migrations named by what they add")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
