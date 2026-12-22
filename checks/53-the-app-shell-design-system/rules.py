#!/usr/bin/env python3
"""Gate 53: the product rules, statically.

    python3 -I rules.py

- Every import in web/app/src is relative and stays inside web/app/src, or is @salsa/elements,
  @salsa/client or @salsa/api (their public entries alone) or one of the stack's packages
  (preact, preact/hooks and preact/jsx-runtime); `node:` modules only in tests.
- Nothing in web/app names @salsa/client/internal, web/src or packages/.
- fetch(, XMLHttpRequest, WebSocket(, EventSource( and sendBeacon( appear in web/app/src only in
  sign-in.ts (tests aside), and no HTML sink (innerHTML, outerHTML, insertAdjacentHTML,
  document.write, Preact's dangerouslySetInnerHTML) at all.
- The /auth/ paths are sign-in.ts's alone, exactly AUTH_PATHS, and api/openapi.json's description
  names each: /auth/oidc/start and /auth/logout, /auth/methods, /auth/passkey/start and
  /auth/passkey/finish, first run's /auth/setup/start and /auth/setup/finish, an invitation's
  /auth/invite/start and /auth/invite/finish, and an admin's /auth/step-up/start and
  /auth/step-up/finish.
- In web/packages/api/src, only index.ts calls fetch.

Run from anywhere; paths are the repository's. Standard library only.
"""

from __future__ import annotations

import json
import os
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
APP = ROOT / "web" / "app"
SRC = APP / "src"
API_SRC = ROOT / "web" / "packages" / "api" / "src"
# @salsa/elements/lists is the package's list elements alone.
SALSA = {"@salsa/elements", "@salsa/elements/lists", "@salsa/client", "@salsa/api"}
# The stack's modules, exactly (no preact/compat).
STACK = ("preact", "preact/hooks", "preact/jsx-runtime")
SIGN_IN = SRC / "sign-in.ts"
AUTH_PATHS = {"/auth/oidc/start", "/auth/logout",
              # The sign-in methods, a passkey's sign-in, and first run.
              "/auth/methods", "/auth/passkey/start", "/auth/passkey/finish",
              "/auth/setup/start", "/auth/setup/finish",
              # An invitation's link, used with a new passkey.
              "/auth/invite/start", "/auth/invite/finish",
              # An admin's step-up, with a passkey.
              "/auth/step-up/start", "/auth/step-up/finish"}
EXTS = (".ts", ".tsx", ".js", ".jsx", ".mts")
SPEC = re.compile(
    r"""(?:\bimport\s*(?:type\s+)?[\w*{}\s,$]*?\bfrom\s*|\bexport\s*(?:type\s+)?[\w*{}\s,$]*?\bfrom\s*|\bimport\s*\(\s*|\bimport\s*)"""
    r"""["']([^"'\n]+)["']"""
)
NETWORK = re.compile(r"\bfetch\s*\(|\bXMLHttpRequest\b|\bWebSocket\s*\(|\bEventSource\s*\(|\bsendBeacon\s*\(")
SINKS = re.compile(r"\binnerHTML\b|\bouterHTML\b|\binsertAdjacentHTML\b|\bdocument\.write(?:ln)?\b|\bdangerouslySetInnerHTML\b")
AUTH = re.compile(r"""["'`](/auth/[^"'`?\s]*)""")

problems: list[str] = []


def problem(text: str) -> None:
    problems.append(text)


def sources(root: Path):
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = [d for d in dirnames if d not in ("node_modules", "dist")]
        for name in sorted(filenames):
            if name.endswith(EXTS) and not name.endswith(".d.ts"):
                yield Path(dirpath) / name


def is_test(path: Path) -> bool:
    return re.search(r"\.test\.(?:ts|tsx|js|mts)$", path.name) is not None


def strip_comments(text: str) -> str:
    """The text with // and /* */ comments blanked (strings are left alone, roughly: enough for the
    patterns here, which only look for code)."""
    out, i, n, quote = [], 0, len(text), None
    while i < n:
        c = text[i]
        if quote:
            out.append(c)
            if c == "\\" and i + 1 < n:
                out.append(text[i + 1])
                i += 2
                continue
            if c == quote:
                quote = None
            i += 1
        elif c in "\"'`":
            quote = c
            out.append(c)
            i += 1
        elif text.startswith("//", i):
            j = text.find("\n", i)
            j = n if j < 0 else j
            out.append(" " * (j - i))
            i = j
        elif text.startswith("/*", i):
            j = text.find("*/", i + 2)
            j = n if j < 0 else j + 2
            out.append(re.sub(r"[^\n]", " ", text[i:j]))
            i = j
        else:
            out.append(c)
            i += 1
    return "".join(out)


def stack_ok(spec: str) -> bool:
    return spec in STACK


def imports() -> None:
    if not SRC.is_dir():
        problem("web/app/src is missing")
        return
    for path in sources(SRC):
        rel = path.relative_to(ROOT)
        code = strip_comments(path.read_text(encoding="utf-8"))
        for spec in SPEC.findall(code):
            spec = spec.split("?", 1)[0]
            if spec.startswith("."):
                target = (path.parent / spec).resolve()
                if SRC.resolve() not in target.parents and target != SRC.resolve():
                    problem(f"{rel} imports {spec!r}, outside web/app/src")
            elif spec.startswith("node:"):
                if not is_test(path):
                    problem(f"{rel} imports {spec!r}: node modules only in tests")
            elif spec in SALSA or stack_ok(spec):
                continue
            else:
                problem(f"{rel} imports {spec!r}: the app imports only {sorted(SALSA)} and the stack's packages {list(STACK)}")
    for path in [*sources(APP), APP / "index.html", APP / "tsconfig.json"]:
        if not path.is_file():
            continue
        text = path.read_text(encoding="utf-8")
        for name in ("@salsa/client/internal", "web/src", "packages/"):
            if name in text:
                problem(f"{path.relative_to(ROOT)} names {name}")


def network() -> None:
    found_auth: set[str] = set()
    for path in sources(SRC):
        rel = path.relative_to(ROOT)
        code = strip_comments(path.read_text(encoding="utf-8"))
        sink = SINKS.search(code)
        if sink:
            problem(f"{rel} uses an HTML sink ({sink.group(0)})")
        if is_test(path):
            continue
        call = NETWORK.search(code)
        if path != SIGN_IN and call:
            problem(f"{rel} calls the network ({call.group(0).strip()}): only @salsa/api and sign-in.ts do")
        paths = set(AUTH.findall(code))
        if paths and path != SIGN_IN:
            problem(f"{rel} names {sorted(paths)}: only sign-in.ts names the sign-in routes")
        if path == SIGN_IN:
            found_auth |= paths
    if not SIGN_IN.is_file():
        problem("web/app/src/sign-in.ts is missing")
    elif found_auth != AUTH_PATHS:
        problem(f"web/app/src/sign-in.ts names the routes {sorted(found_auth)}, not {sorted(AUTH_PATHS)}")
    try:
        desc = json.loads((ROOT / "api" / "openapi.json").read_text(encoding="utf-8"))["info"]["description"]
    except (OSError, ValueError, KeyError) as e:
        problem(f"api/openapi.json: {e}")
        desc = ""
    for p in sorted(AUTH_PATHS):
        if p not in desc:
            problem(f"api/openapi.json's description doesn't name {p}")
    if not API_SRC.is_dir():
        problem("web/packages/api/src is missing")
        return
    for path in sources(API_SRC):
        if is_test(path) or path.name == "index.ts":
            continue
        code = strip_comments(path.read_text(encoding="utf-8"))
        if NETWORK.search(code):
            problem(f"{path.relative_to(ROOT)} calls the network: only web/packages/api/src/index.ts does")


def main() -> int:
    imports()
    network()
    for p in problems:
        print(f"FAIL: {p}", file=sys.stderr)
    if problems:
        return 1
    print("ok: the app imports only the packages' public entries and the stack, and reaches Salsa only through @salsa/api and sign-in.ts")
    return 0


if __name__ == "__main__":
    sys.exit(main())
