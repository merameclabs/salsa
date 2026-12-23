#!/usr/bin/env python3
"""The licences of the npm packages, as `cargo deny` holds the crates' (deny.toml).

Every package-lock.json the repository tracks (the web client's, the documentation site's, the
examples' and the checks' own) names each package it installs with its licence, so this reads the
lockfiles alone: no install, and nothing from the network. It fails on a package that

- names no licence, or one that isn't an SPDX expression;
- is under a licence outside deny.toml's `[licenses] allow` and NPM_ALLOW below;
- is installed for more than development (no `"dev": true`: what a build may bundle and ship) and
  is under a licence outside RUNTIME_ALLOW, which is narrower.

In an expression, `A OR B` passes when either does, `A AND B` when both do, and `A WITH E` is a
licence of its own, allowed only when the list names it whole (as deny.toml names
`Apache-2.0 WITH LLVM-exception`). A licence is spelled as SPDX spells it: `mit` isn't `MIT`.

A lockfile's own packages (its root, a workspace's members and the links to them) are Salsa's, and
aren't read.

    python3 -I checks/crates/npm-licences.py                  # every tracked package-lock.json
    python3 -I checks/crates/npm-licences.py LOCKFILE…        # these
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(os.environ.get("REPO_ROOT") or Path(__file__).resolve().parents[2])

# Permissive licences that npm packages here carry and no crate does, so deny.toml doesn't name them.
NPM_ALLOW = {"0BSD", "CC0-1.0"}
# What a package that isn't development-only may be under: no MPL-2.0 (file-level copyleft) in
# what a bundle ships. Adding to it is a decision, not a fix.
RUNTIME_ALLOW = {"MIT", "Apache-2.0", "ISC", "BSD-2-Clause", "BSD-3-Clause", "0BSD"}

TOKEN = re.compile(r"\s*(\(|\)|[A-Za-z0-9.+-]+)")


def allowed(expression: str, allow: set[str]) -> bool:
    """Whether the SPDX expression is met by the licences of `allow`. ValueError: it isn't one."""
    tokens: list[str] = []
    at = 0
    text = expression.strip()
    while at < len(text):
        match = TOKEN.match(text, at)
        if not match:
            raise ValueError(f"not an SPDX expression: {expression!r}")
        tokens.append(match.group(1))
        at = match.end()
    tokens.reverse()  # a stack: the next token is the last

    def name() -> str:
        if not tokens or tokens[-1] in ("(", ")", "AND", "OR", "WITH"):
            raise ValueError(f"not an SPDX expression: {expression!r}")
        return tokens.pop()

    def term() -> bool:
        if tokens and tokens[-1] == "(":
            tokens.pop()
            value = either()
            if not tokens or tokens.pop() != ")":
                raise ValueError(f"not an SPDX expression: {expression!r}")
            return value
        licence = name()
        if tokens and tokens[-1] == "WITH":
            tokens.pop()
            licence = f"{licence} WITH {name()}"
        return licence in allow

    def both() -> bool:
        value = term()
        while tokens and tokens[-1] == "AND":
            tokens.pop()
            value = term() and value  # term() first: the whole expression is parsed
        return value

    def either() -> bool:
        value = both()
        while tokens and tokens[-1] == "OR":
            tokens.pop()
            value = both() or value
        return value

    value = either()
    if tokens:
        raise ValueError(f"not an SPDX expression: {expression!r}")
    return value


def problems(lock: dict, allow: set[str], runtime: set[str]) -> list[str]:
    """What is wrong with the licences of one lockfile's packages, a line each."""
    if lock.get("lockfileVersion") != 3 or not isinstance(lock.get("packages"), dict):
        return ["not a version 3 lockfile with `packages`: write it again with a current npm"]
    found = []
    for path, package in sorted(lock["packages"].items()):
        if "node_modules/" not in path or package.get("link"):
            continue  # the root, a workspace's member, or the link to one
        what = f"{path.rpartition('node_modules/')[2]} {package.get('version', '?')}"
        licence = package.get("license")
        if not isinstance(licence, str) or not licence.strip():
            found.append(f"{what}: no licence")
            continue
        try:
            if not allowed(licence, allow):
                found.append(f"{what}: {licence} isn't a licence deny.toml or NPM_ALLOW allows")
            elif not package.get("dev") and not allowed(licence, runtime):
                found.append(f"{what}: {licence} isn't allowed outside development (RUNTIME_ALLOW)")
        except ValueError as error:
            found.append(f"{what}: {error}")
    return found


def main(argv: list[str]) -> int:
    allow = set(tomllib.loads((ROOT / "deny.toml").read_text())["licenses"]["allow"]) | NPM_ALLOW
    if argv:
        lockfiles = [Path(arg) for arg in argv]
    else:
        listed = subprocess.run(["git", "ls-files", "-z", "--", "package-lock.json", "**/package-lock.json"],
                                cwd=ROOT, capture_output=True, text=True, check=True).stdout
        lockfiles = [ROOT / name for name in listed.split("\0") if name]
        if not lockfiles:
            print("FAIL: git lists no package-lock.json", file=sys.stderr)
            return 1
    failed = packages = 0
    for lockfile in lockfiles:
        lock = json.loads(lockfile.read_text())
        packages += sum("node_modules/" in path for path in lock.get("packages", {}))
        for problem in problems(lock, allow, RUNTIME_ALLOW):
            failed += 1
            print(f"FAIL: {os.path.relpath(lockfile, ROOT)}: {problem}", file=sys.stderr)
    if failed:
        return 1
    print(f"npm licences: {packages} packages of {len(lockfiles)} lockfiles, each under an allowed licence")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
