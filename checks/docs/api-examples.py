#!/usr/bin/env python3
"""The living docs' curl examples of the API run as written.

    api-examples.py [ROOT]     checks the living docs' curl commands against api/openapi.json;
                               exits 1 with each fault

A curl command in a living doc (ui-words.py's list) that calls `/api/v1/…` must name an operation
of the contract (its method: `-X`, else POST with `--json` or `-d`, else GET), and, when that
operation answers 428 (an edit needs a precondition), send `If-Match` or
`If-None-Match`. A command runs on over lines ending in `\\`. The field templates' PUT and DELETE
in docs/homelab.md once sent none: run as written, both answered 428.
"""

from __future__ import annotations

import importlib.util
import json
import re
import shlex
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("ui_words", HERE / "ui-words.py")
assert _spec is not None and _spec.loader is not None
ui_words = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(ui_words)

PRECONDITIONS = ("if-match", "if-none-match")


def commands(text: str) -> list[tuple[int, str]]:
    """Each curl command in `text`, with its first line's number, continued lines joined."""
    lines = text.splitlines()
    out = []
    number = 0
    while number < len(lines):
        line = lines[number]
        start = number + 1
        # Inline (`curl …`) or a line of a block; a command in a block ends with its line.
        for m in re.finditer(r"`(curl [^`]*)`", line):
            out.append((start, m.group(1)))
        if re.match(r"\s*(\$ )?curl ", line):
            command = line.strip().removeprefix("$ ")
            while command.endswith("\\") and number + 1 < len(lines):
                number += 1
                command = command[:-1] + " " + lines[number].strip()
            out.append((start, command))
        number += 1
    return out


def operations(contract: dict) -> list[tuple[str, re.Pattern[str], dict]]:
    """(method, the path's pattern, the operation) for each operation of the contract."""
    out = []
    for path, item in contract["paths"].items():
        pattern = re.compile(
            "^" + re.sub(r"\\\{[^}]*\\\}", "[^/]+", re.escape(path)) + "$"
        )
        for method, op in item.items():
            if isinstance(op, dict) and "responses" in op:
                out.append((method.upper(), pattern, op))
    return out


def fault(command: str, ops: list[tuple[str, re.Pattern[str], dict]]) -> str | None:
    """What is wrong with one curl command, or None (or when it doesn't call /api/v1)."""
    if "/api/v1/" not in command:
        return None
    try:
        words = shlex.split(command, comments=True)
    except ValueError as e:
        return f"can't read it: {e}"
    method, headers, url, body = None, [], None, False
    i = 1
    while i < len(words):
        w = words[i]
        if w in ("-X", "--request") and i + 1 < len(words):
            method, i = words[i + 1].upper(), i + 2
            continue
        if w in ("-H", "--header") and i + 1 < len(words):
            headers.append(words[i + 1].split(":", 1)[0].strip().lower())
            i += 2
            continue
        if w in ("--json", "-d", "--data", "--data-raw", "--data-binary") and i + 1 < len(words):
            body, i = True, i + 2
            continue
        if "/api/v1/" in w:
            url = w
        i += 1
    if url is None:
        return None
    path = "/" + url.split("/api/v1/", 1)[1].split("?", 1)[0].split("#", 1)[0]
    method = method or ("POST" if body else "GET")
    for m, pattern, op in ops:
        if m == method and pattern.match(path):
            if "428" in op["responses"] and not any(h in PRECONDITIONS for h in headers):
                return (
                    f"{method} {path} ({op.get('operationId', '?')}) needs If-Match or "
                    "If-None-Match, else it answers 428"
                )
            return None
    return f"{method} {path} is no operation of api/openapi.json"


def faults(root: Path) -> list[str]:
    ops = operations(json.loads((root / "api/openapi.json").read_text()))
    out = []
    for doc in ui_words.living_docs(root):
        for number, command in commands(doc.read_text()):
            why = fault(command, ops)
            if why:
                out.append(f"{doc.relative_to(root)}:{number}: {why}")
    return out


def main() -> int:
    root = Path(sys.argv[1]) if len(sys.argv) > 1 else HERE.parents[1]
    found = faults(root)
    for f in found:
        print(f)
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
