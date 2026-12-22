#!/usr/bin/env python3
"""The store's seam holds (crates/salsa-control/src/db/).

    seam.py          # check the checkout: exit 1, naming each fault
    seam.py paths    # every path it reads, for map.lint

Two rules, read from the sources with no build, so that a change is told in a second:

1. **One place owns the connection.** No file under crates/ outside the seam names rusqlite or
   the Postgres client (postgres-protocol): a store module written to either runs on one store
   only. The seam's own crate declares the two dependencies. The files of EXCEPTIONS may name
   rusqlite, each for its reason; a path there that names it no longer is a fault too, so the list
   only shrinks.
2. **A migration is written for both stores.** store.rs's `MIGRATIONS` is SQLite's list, and
   store/postgres.rs holds Postgres's: the whole schema at `BASELINE_VERSION`, then `MIGRATIONS`,
   whose length is by its type SQLite's less the baseline (so a migration for one store only
   doesn't compile). This holds that shape, and that the two lists name the same versions:
   `SCHEMA_VN` for each N after the baseline up to store.rs's `NUMBERED`, then each
   `migration!("NAME")` (`, postgres` in Postgres's), in both, in order, with its two files,
   `store/migrations/NAME.sql` and `NAME.postgres.sql`.
"""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SEAM = "crates/salsa-control/src/db/"
STORE = "crates/salsa-control/src/store.rs"
POSTGRES = "crates/salsa-control/src/store/postgres.rs"
# What names a store's client: the crates, as a manifest and as Rust write them.
CLIENTS = re.compile(r"rusqlite|postgres[-_]protocol")
# The seam's crate declares its two clients; nothing else of its manifest may change that.
MANIFEST = "crates/salsa-control/Cargo.toml"
MANIFEST_LINES = {"postgres-protocol.workspace = true", "rusqlite.workspace = true"}
# Files outside the seam that may name rusqlite, and why.
EXCEPTIONS = {
    # Black-box tests of the `salsa` binary on a SQLite state directory: they change the file
    # behind salsa's back, as someone who holds it would, to see `salsa audit verify` and
    # `salsa target` notice. They are tests of SQLite's file, not store modules.
    "crates/salsa/tests/anchors.rs": "it rewrites a SQLite store's audit rows behind salsa's back",
    "crates/salsa/tests/targets.rs": "it reads a SQLite store's file as salsa left it",
    "crates/salsa/tests/outage.rs": "it takes the kill log away from a running server, in its SQLite file",
    "crates/salsa/tests/backup.rs": "it moves a restored SQLite store's schema version past this build's, as a newer salsa leaves it",
    "crates/salsa/Cargo.toml": "the dev-dependency of those four tests",
}


def tracked(root: Path) -> list[str]:
    """The tracked files under crates/ (and those not yet committed, less the ignored)."""
    out = subprocess.run(
        ["git", "-C", str(root), "ls-files", "--cached", "--others", "--exclude-standard", "--", "crates"],
        capture_output=True, text=True, check=True).stdout
    return sorted(p for p in out.splitlines() if (root / p).is_file())


def seam_faults(files: dict[str, str]) -> list[str]:
    """Rule 1, over `files` (path to text)."""
    faults = []
    named = set()
    for path, text in sorted(files.items()):
        if path.startswith(SEAM):
            continue
        for number, line in enumerate(text.splitlines(), 1):
            if not CLIENTS.search(line):
                continue
            if path == MANIFEST and line.strip() in MANIFEST_LINES:
                continue
            if path in EXCEPTIONS and "rusqlite" in line and not re.search(r"postgres[-_]protocol", line):
                named.add(path)
                continue
            faults.append(
                f"{path}:{number}: names a store's client outside the seam ({SEAM}): {line.strip()[:120]}\n"
                f"    write the statement through crate::db (Connection, params!, Row), which runs it on both stores")
    for path, why in sorted(EXCEPTIONS.items()):
        if path not in named:
            faults.append(f"{path} no longer names rusqlite ({why}): take it off seam.py's EXCEPTIONS")
    return faults


SQLITE_LIST = r"const MIGRATIONS: &\[&str\] = &\["
POSTGRES_LIST = r"const MIGRATIONS: \[&str; super::MIGRATIONS\.len\(\) - BASELINE_VERSION\] =\s*\["
MIGRATIONS_DIR = "crates/salsa-control/src/store/migrations/"


def versions(text: str, head: str = SQLITE_LIST) -> list[int | str] | None:
    """What the list that starts `head` names, in order: N for `SCHEMA_VN`, NAME for
    `migration!("NAME")` (or `migration!("NAME", postgres)`), -1 for anything else; None with no
    such list."""
    listed = re.search(head + r"(.*?)\n\];", text, re.S)
    if not listed:
        return None
    out: list[int | str] = []
    body = re.sub(r"//[^\n]*", "", listed[1])
    for named, other in re.findall(r'migration!\(\s*"([^"]*)"\s*(?:,\s*postgres\s*)?\)|([^\s,][^,]*)', body):
        m = re.fullmatch(r"SCHEMA_V(\d+)", other.strip())
        out.append(named if named else int(m[1]) if m else -1)
    return out


def label(key: int | str) -> str:
    return str(key) if isinstance(key, int) else f"{key!r}"


def migration_faults(store: str, postgres: str, files: set[str] | None = None) -> list[str]:
    """Rule 2, over the two files' text; and, given `files` (the tracked paths), that each named
    migration has its two halves' files."""
    faults = []
    sqlite = versions(store)
    if sqlite is None:
        return [f"{STORE}: no `const MIGRATIONS: &[&str] = &[...]`"]
    numbered = re.search(r"pub\(crate\) const NUMBERED: usize = (\d+);", store)
    if not numbered:
        return [f"{STORE}: no `pub(crate) const NUMBERED: usize = N;`"]
    numbered = int(numbered[1])
    baseline = re.search(r"pub\(crate\) const BASELINE_VERSION: usize = (\d+);", postgres)
    if not baseline:
        return [f"{POSTGRES}: no `pub(crate) const BASELINE_VERSION: usize = N;`"]
    base = int(baseline[1])
    # The type that makes a one-sided migration a compile error.
    pg = versions(postgres, POSTGRES_LIST)
    if pg is None:
        return [f"{POSTGRES}: `MIGRATIONS` is no longer `[&str; super::MIGRATIONS.len() - BASELINE_VERSION]`: "
                "its length must be SQLite's list's less the baseline, by its type"]
    old, named = sqlite[:numbered], sqlite[numbered:]
    if old != list(range(1, numbered + 1)):
        faults.append(f"{STORE}: MIGRATIONS lists {old} first, want SCHEMA_V1 to SCHEMA_V{numbered} (NUMBERED)")
    for i, key in enumerate(named, numbered + 1):
        if not isinstance(key, str):
            faults.append(f"{STORE}: MIGRATIONS lists {'SCHEMA_V' + str(key) if key > 0 else 'something'} at {i}, "
                          f'after NUMBERED ({numbered}): a migration there is `migration!("NAME")`, named by what it adds')
    want = sqlite[base:]
    if pg != want:
        missing = [k for k in want if k not in pg]
        extra = [k for k in pg if k not in want]
        detail = "; ".join(filter(None, [
            f"no Postgres half of version {', '.join(map(label, missing))}" if missing else "",
            f"a Postgres migration with no SQLite half: {', '.join(map(label, extra))}" if extra else "",
        ])) or f"it lists {pg}, want {want}"
        faults.append(f"{POSTGRES}: a migration exists for one store only: {detail}.\n"
                      f'    A migration is migration!("NAME") in {STORE} (SQLite) and migration!("NAME", postgres) in '
                      f"{POSTGRES} (Postgres), each the last of its MIGRATIONS")
    for n in pg:
        if isinstance(n, int) and n > 0 and not re.search(rf"const SCHEMA_V{n}: &str = ", postgres):
            faults.append(f"{POSTGRES}: MIGRATIONS lists SCHEMA_V{n}, and no `const SCHEMA_V{n}: &str` is there")
    if files is not None:
        for name in dict.fromkeys(k for k in [*named, *pg] if isinstance(k, str)):
            for half in (f"{name}.sql", f"{name}.postgres.sql"):
                if MIGRATIONS_DIR + half not in files:
                    faults.append(f'{MIGRATIONS_DIR}{half}: no such file, and migration!("{name}") is listed')
    if base > len(sqlite):
        faults.append(f"{POSTGRES}: BASELINE_VERSION is {base}, past SQLite's version {len(sqlite)}")
    return faults


def main(argv: list[str]) -> int:
    files = tracked(ROOT)
    if argv == ["paths"]:
        print("\n".join(files))
        return 0
    if argv:
        print(__doc__.strip(), file=sys.stderr)
        return 2
    texts = {}
    for path in files:
        if path.endswith((".rs", "Cargo.toml")):
            texts[path] = (ROOT / path).read_text(errors="replace")
    faults = seam_faults(texts)
    faults += migration_faults(texts.get(STORE, ""), texts.get(POSTGRES, ""), set(files))
    for fault in faults:
        print(f"FAIL: {fault}", file=sys.stderr)
    if faults:
        return 1
    print(f"ok: {len(texts)} files under crates/, the seam alone names a store's client; "
          f"{len(versions(texts[STORE]) or [])} migrations, each for both stores")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
