#!/usr/bin/env python3
"""A migration keeps the salsa before it running (store.rolling).

    rolling.py          # check the checkout: exit 1, naming each fault and the rule
    rolling.py paths    # every path it reads, for map.lint

While a cluster is upgraded node by node, the nodes not yet upgraded run on the store that the
first upgraded node migrated: two adjoining versions on one store. So a migration after store.rs's
`ROLLING_AFTER` may only add what the older salsa can ignore. This refuses, in either half of a
migration (`store/migrations/NAME.sql`, `NAME.postgres.sql`), with no build:

1. What breaks the older salsa: a table, a view or an index dropped; a table or a column renamed;
   a column dropped, its type changed, made NOT NULL or its default dropped; a column added NOT
   NULL with no default (the older salsa's inserts don't write it); a unique index or a constraint
   (UNIQUE, PRIMARY KEY, CHECK, FOREIGN KEY, EXCLUDE) made on a table the migration didn't make (the
   older salsa's writes may break it). Names are read quoted or not, with a schema or without. Unless the migration's first
   line says `-- removes what no salsa since NAME reads`, NAME an earlier migration: no salsa from
   NAME's version on reads what it removes, and the store then takes none older (store.rs,
   `REMOVES`).
2. That line where the migration removes nothing, names no earlier migration, or says another
   thing in the other half.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
STORE = "crates/salsa-control/src/store.rs"
DIR = "crates/salsa-control/src/store/migrations/"
HEADER = re.compile(r"-- removes what no salsa since (\w+) reads")
RULE = (
    "the rule (checks/README.md, \"Bumps the store's schema\"): a migration keeps the salsa before it "
    "running, which runs beside the new one on the same store while a cluster is upgraded node by node. It adds "
    "tables, columns that may be NULL or have a default, and indexes (a unique index or a constraint on a "
    "table it makes alone). Something it removes (a table, a column, an "
    "index, a name, a column's type) no salsa may read any more: stop reading it in one change, let a migration "
    "merge after that change, and remove it in a later one whose first line is `-- removes what no salsa since "
    "NAME reads`, NAME the migration that merged after the reading stopped")

# Each kind of statement that breaks the older salsa: (pattern on one statement, what it does).
# `statements` gives each with its names unquoted, ALTER TABLE's ONLY left out and one action to
# an ALTER TABLE; a name may have its schema before it (`public.targets`).
NAME = r"(?:\w+\.)?(\w+)"
TABLE = rf"^alter\s+table\s+(?:if\s+exists\s+)?{NAME}\s+"
BREAKS = [
    (re.compile(rf"^drop\s+(?:table|view)\s+(?:if\s+exists\s+)?{NAME}"), "drops the table {0}"),
    (re.compile(rf"^drop\s+index\s+(?:concurrently\s+)?(?:if\s+exists\s+)?{NAME}"), "drops the index {0}"),
    (re.compile(rf"{TABLE}rename\b"), "renames {0} or one of its columns"),
    (re.compile(rf"{TABLE}drop\s+(?:column\s+)?(?:if\s+exists\s+)?(?!constraint\b)(\w+)"),
     "drops the column {0}.{1}"),
    (re.compile(rf"{TABLE}alter\s+(?:column\s+)?(\w+)\s+"
                r"(?:type|set\s+data\s+type|set\s+not\s+null|drop\s+default)\b"),
     "changes the column {0}.{1} (its type, NOT NULL or its default)"),
]
ADD_COLUMN = re.compile(rf"{TABLE}add\s+(?:column\s+)?(?:if\s+not\s+exists\s+)?(\w+)(.*)$")
# A constraint added to a table: the older salsa's writes may break it, unless the migration made
# the table.
ADD_CONSTRAINT = re.compile(rf"{TABLE}add\s+(?:constraint\s+\w+\s+)?"
                            r"(unique|primary\s+key|check|foreign\s+key|exclude)\b")
CREATE_TABLE = re.compile(rf"^create\s+table\s+(?:if\s+not\s+exists\s+)?{NAME}")
UNIQUE_INDEX = re.compile(rf"^create\s+unique\s+index\s+(?:concurrently\s+)?(?:if\s+not\s+exists\s+)?"
                          rf"(?:{NAME}\s+)?on\s+(?:only\s+)?{NAME}")
ALTER = re.compile(rf"^(alter\s+table\s+(?:if\s+exists\s+)?)(?:only\s+)?({NAME})\s+(.*)$")


def names(store: str) -> tuple[str, list[str]]:
    """store.rs's `ROLLING_AFTER`, and the name of each migration! in `MIGRATIONS`, in order."""
    after = re.search(r'const ROLLING_AFTER: &str = "(\w+)";', store)
    if not after:
        raise ValueError(f'{STORE}: no `const ROLLING_AFTER: &str = "NAME";`')
    listed = re.search(r"const MIGRATIONS: &\[&str\] = &\[(.*?)\n\];", store, re.S)
    if not listed:
        raise ValueError(f"{STORE}: no `const MIGRATIONS: &[&str] = &[...]`")
    named = re.findall(r'migration!\(\s*"([^"]*)"\s*\)', re.sub(r"//[^\n]*", "", listed[1]))
    if after[1] not in named:
        raise ValueError(f"{STORE}: ROLLING_AFTER names {after[1]!r}, which MIGRATIONS doesn't list")
    return after[1], named


def statements(sql: str) -> list[str]:
    """`sql`'s statements, lower case and on one line each: comments, quoted strings and Postgres's
    `$$` bodies left out, quoted names ("host", `host`, [host]) unquoted, and an ALTER TABLE of
    several actions (Postgres's `ALTER TABLE t ADD a int, DROP b`) one statement to each."""
    sql = re.sub(r"\$\$.*?\$\$", "''", sql, flags=re.S)
    sql = re.sub(r"'(?:[^']|'')*'", "''", sql)
    sql = re.sub(r"--[^\n]*", "", sql)
    sql = re.sub(r'"((?:[^"]|"")*)"|`([^`]*)`|\[(\w+)\]', lambda m: next(g for g in m.groups() if g is not None),
                 sql)
    out = []
    for s in sql.split(";"):
        s = " ".join(s.split()).lower()
        if not s:
            continue
        if m := ALTER.match(s):
            out += [f"{m[1]}{m[2]} {action}" for action in top_level(m[4], ",")]
        else:
            out.append(s)
    return out


def top_level(text: str, sep: str) -> list[str]:
    """`text` split at each `sep` outside parentheses, each part stripped."""
    parts, depth, start = [], 0, 0
    for i, c in enumerate(text):
        depth += (c == "(") - (c == ")")
        if c == sep and depth == 0:
            parts.append(text[start:i])
            start = i + 1
    parts.append(text[start:])
    return [p.strip() for p in parts if p.strip()]


def breaks(sql: str) -> list[str]:
    """What the statements of `sql` do that the older salsa can't run beside."""
    made = {m[1] for s in statements(sql) if (m := CREATE_TABLE.match(s))}
    out = []
    for s in statements(sql):
        for pattern, what in BREAKS:
            if m := pattern.match(s):
                out.append(what.format(*m.groups()))
        if (m := ADD_COLUMN.match(s)) and m[2] not in ("constraint", "unique", "primary", "check", "foreign",
                                                       "exclude"):
            rest = m[3]
            if re.search(r"\bnot\s+null\b", rest) and not re.search(r"\bdefault\b", rest):
                out.append(f"adds the column {m[1]}.{m[2]} NOT NULL with no default")
        if (m := UNIQUE_INDEX.match(s)) and m[2] not in made:
            out.append(f"makes the unique index {m[1] or '(unnamed)'} on {m[2]}, a table it didn't make")
        if (m := ADD_CONSTRAINT.match(s)) and m[1] not in made:
            out.append(f"adds a {m[2].upper()} constraint to {m[1]}, a table it didn't make")
    return out


def faults(files: dict[str, str]) -> list[str]:
    after, named = names(files.get(STORE, ""))
    out = []
    for i, name in enumerate(named):
        if i <= named.index(after):
            continue
        said = {}
        for half in (f"{DIR}{name}.sql", f"{DIR}{name}.postgres.sql"):
            sql = files.get(half)
            if sql is None:
                continue  # store.seam's to say
            first = sql.split("\n", 1)[0].strip()
            header = HEADER.fullmatch(first)
            said[half] = header[1] if header else None
            done = breaks(sql)
            if header is None:
                for what in done:
                    out.append(f"{half}: the migration {name} {what}, and the salsa before it may read it\n    {RULE}")
                continue
            if not done:
                out.append(f"{half}:1: the migration {name} says it removes what no salsa since {header[1]} reads, "
                           "and removes nothing: take the line out (it makes the store refuse older salsa for nothing)")
            if header[1] not in named[:i]:
                out.append(f"{half}:1: the migration {name} says no salsa since {header[1]} reads what it removes, "
                           f"and {header[1]} is no migration before it in {STORE}'s MIGRATIONS\n    {RULE}")
        if len(set(said.values())) > 1:
            out.append(f"{DIR}{name}: its two halves say different things on their first line "
                       f"({', '.join(f'{p}: {v!r}' for p, v in said.items())}): the same `-- removes what no salsa "
                       "since NAME reads` in both, or in neither")
    return out


def paths() -> list[str]:
    return [STORE] + sorted(str(p.relative_to(ROOT)) for p in (ROOT / DIR).glob("*.sql"))


def main(argv: list[str]) -> int:
    if argv == ["paths"]:
        print("\n".join(paths()))
        return 0
    if argv:
        print(__doc__.strip(), file=sys.stderr)
        return 2
    files = {p: (ROOT / p).read_text(errors="replace") for p in paths()}
    try:
        found = faults(files)
    except ValueError as e:
        found = [str(e)]
    for fault in found:
        print(f"FAIL: {fault}", file=sys.stderr)
    if found:
        return 1
    after, named = names(files[STORE])
    print(f"ok: the {len(named) - named.index(after) - 1} migrations after {after} keep the salsa before each running")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
