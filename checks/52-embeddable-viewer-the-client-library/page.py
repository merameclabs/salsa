#!/usr/bin/env python3
"""Gate 52: Salsa's page runs on the client package.

    python3 -I page.py uses-client    # web/app/src and web/src hold the pages, not the client

`uses-client`:
- web/src has no net/, swp/, display/ or audio/ directory: they are @salsa/client's;
- no file under web/app/src, the app, or web/src (tests and the live view aside) makes a worker,
  an audio worklet or a WebAssembly module: the package does (its sessions);
- no file under web/packages/*/src (tests aside) names one of Salsa's HTTP paths (`/api/`, `/auth/`,
  `/oauth/`): the library never calls Salsa's HTTP API, it takes tickets from its host.
  web/packages/api, @salsa/api, exists to call the API: it alone is left out, and gate 53's
  app.rules holds its own rule (only its index.ts calls fetch).
Standard library only.
"""

from __future__ import annotations

import os
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SRC = ROOT / "web" / "src"
APP = ROOT / "web" / "app" / "src"
MAKES = re.compile(
    r"\bnew\s+(?:Shared)?Worker\s*\(|\baudioWorklet\.addModule\s*\("
    r"|\bWebAssembly\.(?:compile|compileStreaming|instantiate|instantiateStreaming)\s*\(|\bnew\s+WebAssembly\.Module\s*\("
)
HTTP = re.compile(r"""["'`]/(?:api|auth|oauth)/""")

problems: list[str] = []


def code_files(root: Path):
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = [d for d in dirnames if d not in ("node_modules", "dist", "codecs")]
        for name in filenames:
            if name.endswith((".ts", ".tsx")) and not name.endswith((".test.ts", ".test.tsx", ".d.ts")):
                yield Path(dirpath) / name


def uses_client() -> None:
    for d in ("net", "swp", "display", "audio"):
        if (SRC / d).exists():
            problems.append(f"web/src/{d}/ is still there: it moves to web/packages/client/src/{d}/")
    read = 0
    for path in (*code_files(APP), *code_files(SRC)):
        rel = path.relative_to(ROOT)
        if "live-view" in rel.parts:
            continue
        read += 1
        for n, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            if MAKES.search(line) and not line.lstrip().startswith(("//", "*", "/*")):
                problems.append(f"{rel}:{n}: the page makes a worker or a WebAssembly module itself: {line.strip()[:120]}")
    if not read:
        problems.append("web/app/src holds no code to read: the app's sources moved, and this check with them")
    packages = ROOT / "web" / "packages"
    for path in code_files(packages) if packages.is_dir() else []:
        rel = path.relative_to(ROOT)
        # The API's clients are exempt: @salsa/api, and @salsa/sdk (an agent's code on Node, which
        # signs in at the token endpoint and calls REST through @salsa/api and MCP itself).
        if rel.parts[:3] in (("web", "packages", "api"), ("web", "packages", "sdk")):
            continue
        for n, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            if HTTP.search(line) and not line.lstrip().startswith(("//", "*", "/*")):
                problems.append(f"{rel}:{n}: a package names Salsa's HTTP API: {line.strip()[:120]}")
    if not packages.is_dir():
        problems.append("web/packages is missing")


def main() -> int:
    modes = {"uses-client": uses_client}
    if len(sys.argv) != 2 or sys.argv[1] not in modes:
        print("usage: python3 -I page.py uses-client", file=sys.stderr)
        return 2
    modes[sys.argv[1]]()
    if problems:
        for p in problems:
            print(f"FAIL: {p}", file=sys.stderr)
        return 1
    print(f"ok: {sys.argv[1]}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
