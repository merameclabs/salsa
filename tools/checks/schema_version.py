#!/usr/bin/env python3
"""Prints the store's schema version, as the build knows it: the checks that read `salsa.db`'s
`PRAGMA user_version` compare it with this, not with a number of their own.

    WANT=$(python3 -I "$REPO_ROOT/tools/checks/schema_version.py")
    python3 -I "$REPO_ROOT/tools/checks/schema_version.py" --tables   # the tables, as a JSON list
    python3 -I "$REPO_ROOT/tools/checks/schema_version.py" --of NAME  # the version migration NAME makes

`--tables` is the store's tables at that version, sorted: those the migrations create, less those
they drop. A check that a store has every table and no other compares it with this. `--of NAME`
is what a check that makes the store just before a migration asks for (that, less one), never a
number of its own: another branch's migration can take that number first.

The version has one source, `crates/salsa-control/src/store.rs`: `SCHEMA_VERSION` is
`MIGRATIONS.len()`. `MIGRATIONS` lists `SCHEMA_V1` to `SCHEMA_VN`, N being `NUMBERED`, each of
which ends `PRAGMA user_version = N;`, then the migrations named by what they add,
`migration!("NAME")`, whose SQL is `store/migrations/NAME.sql` beside store.rs and writes no
version (the runner writes its place in the list). Adding a migration is that, and nothing else.
This reads the list there and fails (exit 1, saying what it found) when the file no longer says
it in that shape, rather than print a number that could be wrong.
"""

from __future__ import annotations

import json
import re
import sys
from pathlib import Path

STORE = Path(__file__).resolve().parents[2] / "crates/salsa-control/src/store.rs"


def migrations_dir(store: Path) -> Path:
    """Where the named migrations' SQL is, for the store.rs at `store`."""
    return store.parent / "store" / "migrations"


def version(text: str, folder: Path | None = None) -> int:
    return len(migrations(text, folder))


def version_of(text: str, name: str, folder: Path | None = None) -> int:
    """The version the migration `name` brings a store to: its place in the list."""
    names = [n for n, _ in listed(text, folder)]
    if name not in names:
        raise ValueError(f"MIGRATIONS lists no migration {name!r}: {[n for n in names if not n.startswith('V')]}")
    return names.index(name) + 1


def tables(text: str, folder: Path | None = None) -> list[str]:
    made: set[str] = set()
    for sql in migrations(text, folder):
        for verb, name in re.findall(r"\b(CREATE|DROP) TABLE (?:IF (?:NOT )?EXISTS )?(\w+)", sql):
            if verb == "CREATE":
                made.add(name)
            else:
                made.discard(name)
    return sorted(made)


def migrations(text: str, folder: Path | None = None) -> list[str]:
    """The SQL of each migration, in order."""
    return [sql for _, sql in listed(text, folder)]


def listed(text: str, folder: Path | None = None) -> list[tuple[str, str]]:
    """Each migration's name (`V7` for `SCHEMA_V7`) and SQL, in order, checking the shape that
    makes its place in the list its version."""
    folder = folder or migrations_dir(STORE)
    if not re.search(r"pub const SCHEMA_VERSION: i64 = MIGRATIONS\.len\(\) as i64;", text):
        raise ValueError("SCHEMA_VERSION is no longer MIGRATIONS.len()")
    numbered = re.search(r"const NUMBERED: usize = (\d+);", text)
    if not numbered:
        raise ValueError("no `const NUMBERED: usize = N;`")
    numbered = int(numbered[1])
    body = re.search(r"const MIGRATIONS: &\[&str\] = &\[(.*?)\n\];", text, re.S)
    if not body:
        raise ValueError("no `const MIGRATIONS: &[&str] = &[...]`")
    entries = re.findall(r'migration!\(\s*"([^"]*)"\s*\)|([^\s,][^,]*)', re.sub(r"//[^\n]*", "", body[1]))
    olds = [f'migration!("{name}")' if name else old.strip() for name, old in entries[:numbered]]
    if olds != [f"SCHEMA_V{i}" for i in range(1, numbered + 1)]:
        raise ValueError(f"MIGRATIONS lists {olds} first, want SCHEMA_V1 to SCHEMA_V{numbered} (NUMBERED)")
    out = []
    for i, (name, old) in enumerate(entries, 1):
        if i <= numbered:
            body = re.search(rf'const SCHEMA_V{i}: &str = "(.*?)";\n', text, re.S)
            if not body:
                raise ValueError(f"no `const SCHEMA_V{i}: &str = \"...\";`")
            sets = re.findall(r"PRAGMA user_version = (\d+);", body[1])
            if sets[-1:] != [str(i)]:
                raise ValueError(f"SCHEMA_V{i} sets user_version to {sets or 'nothing'}, want {i}")
            out.append((f"V{i}", body[1]))
            continue
        if not name:
            raise ValueError(f"MIGRATIONS lists {old.strip()!r} at {i}, after NUMBERED ({numbered}): "
                             'a migration there is `migration!("NAME")`')
        path = folder / f"{name}.sql"
        try:
            sql = path.read_text()
        except OSError:
            raise ValueError(f'migration!("{name}") has no {path}') from None
        if "user_version" in sql:
            raise ValueError(f"{path} writes user_version: the runner writes a migration's version, its place in the list")
        out.append((name, sql))
    return out


def main() -> int:
    args = sys.argv[1:]
    mode = args[0] if args[:1] in (["--tables"], ["--of"]) else None
    args = args[1:] if mode else args
    name = None
    if mode == "--of":
        if not args or args[0].startswith("-"):
            print("usage: schema_version.py --of NAME [STORE_RS]", file=sys.stderr)
            return 2
        name, args = args[0], args[1:]
    if len(args) > 1 or (args and args[0].startswith("-")):
        print("usage: schema_version.py [--tables | --of NAME] [STORE_RS]", file=sys.stderr)
        return 2
    path = Path(args[0]) if args else STORE
    folder = migrations_dir(path)
    try:
        text = path.read_text()
        if mode == "--tables":
            print(json.dumps(tables(text, folder)))
        elif mode == "--of":
            print(version_of(text, name or "", folder))
        else:
            print(version(text, folder))
    except (OSError, ValueError) as e:
        print(f"schema_version.py: {path}: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
