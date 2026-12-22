#!/usr/bin/env python3
"""Gate 53: the app's layout.

    python3 -I layout.py

- web/package.json: the api workspace; the build, typecheck, test and lint:messages scripts;
  axe-core and the stack's packages; every version exact.
- The licences of every package the app ships (package-lock.json's entries that aren't dev-only).
- @salsa/api's package; the app's files, its page with nothing inline, and the tokens in both
  themes; vite.app.config.ts; just sdk-gen writing both clients.
- docs/design/web-app.md's sections, in order; docs/homelab.md's section and the operator guide's
  link to it.

Run from anywhere; paths are the repository's. Standard library only.
"""

from __future__ import annotations

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WEB = ROOT / "web"
APP = WEB / "app"
API = WEB / "packages" / "api"
# The stack's runtime packages, which web/package.json depends on.
STACK = ("preact",)
# Licences that suit Apache-2.0 for what the app ships (SPDX ids, or an OR of them).
PERMISSIVE = {"MIT", "ISC", "BSD-2-Clause", "BSD-3-Clause", "Apache-2.0", "0BSD", "Zlib", "BlueOak-1.0.0"}
EXACT = re.compile(r"\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?")
TOKENS = [
    "--salsa-color-bg", "--salsa-color-surface", "--salsa-color-text", "--salsa-color-text-muted",
    "--salsa-color-border", "--salsa-color-accent", "--salsa-color-accent-text", "--salsa-color-danger",
    "--salsa-color-focus",
]
SECTIONS = ["What the app is", "The stack", "Architecture", "Conventions", "What isn't there yet"]

problems: list[str] = []


def problem(text: str) -> None:
    problems.append(text)


def rel(p: Path) -> str:
    return str(p.relative_to(ROOT))


def load(path: Path) -> dict:
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as e:
        problem(f"{rel(path)}: {e}")
        return {}


def text(path: Path) -> str:
    try:
        return path.read_text(encoding="utf-8")
    except OSError as e:
        problem(f"{rel(path)}: {e}")
        return ""


def licence_ok(value: object) -> bool:
    if not isinstance(value, str):
        return False
    parts = [p.strip() for p in value.strip("()").split(" OR ")]
    return any(p in PERMISSIVE for p in parts)


def workspace() -> None:
    web = load(WEB / "package.json")
    spaces = web.get("workspaces") or []
    for ws in ("packages/client", "packages/elements", "packages/api"):
        if ws not in spaces:
            problem(f"web/package.json's workspaces don't name {ws}")
    scripts = web.get("scripts", {})
    build = scripts.get("build", "")
    app_at = build.find("vite.app.config.ts")
    if app_at < 0:
        problem("web/package.json's build script doesn't build the app (vite build --config vite.app.config.ts)")
    for before in ("@salsa/client", "@salsa/elements", "vite.live-view.config.ts"):
        at = build.find(before)
        if at < 0 or (app_at >= 0 and at > app_at):
            problem(f"web/package.json's build script doesn't build {before} before the app")
    typecheck = scripts.get("typecheck", "")
    if not re.search(r"-p\s+app\b", typecheck):
        problem("web/package.json's typecheck script doesn't type-check the app (tsc --noEmit -p app)")
    if "@salsa/api" not in typecheck:
        problem("web/package.json's typecheck script doesn't type-check @salsa/api")
    if '"app/src/**/*.test.ts"' not in scripts.get("test", ""):
        problem("web/package.json's test script doesn't run \"app/src/**/*.test.ts\"")
    if not re.search(r"scripts/messages-lint\.mjs\s+app/src\b", scripts.get("lint:messages", "")):
        problem("web/package.json has no lint:messages script running scripts/messages-lint.mjs app/src")
    deps = web.get("dependencies", {})
    dev = web.get("devDependencies", {})
    if "axe-core" not in dev:
        problem("web/package.json's devDependencies don't have axe-core")
    for name in STACK:
        if name not in deps:
            problem(f"web/package.json's dependencies don't have {name} (the stack's)")
    manifests = [WEB / "package.json", *sorted((WEB / "packages").glob("*/package.json"))]
    for m in manifests:
        pkg = load(m)
        for kind in ("dependencies", "devDependencies", "peerDependencies", "optionalDependencies"):
            for name, version in pkg.get(kind, {}).items():
                if not isinstance(version, str) or not EXACT.fullmatch(version):
                    problem(f"{rel(m)}: {kind} {name} is {version!r}, not an exact version")


def licences() -> None:
    lock = load(WEB / "package-lock.json")
    for path, entry in sorted(lock.get("packages", {}).items()):
        if not path.startswith("node_modules/") or entry.get("dev") or entry.get("link"):
            continue
        if entry.get("devOptional") and not entry.get("optional"):
            continue
        name = path.rsplit("node_modules/", 1)[-1]
        lic = entry.get("license")
        if lic is None:
            pkg = WEB / path / "package.json"
            lic = load(pkg).get("license") if pkg.is_file() else None
        if not licence_ok(lic):
            problem(f"web/package-lock.json: {name} ships with the app under licence {lic!r}, which isn't one of {sorted(PERMISSIVE)}")


def api_package() -> None:
    pkg = load(API / "package.json")
    # Its version is the API's (checks/embed/stability.py ties them).
    api_version = load(ROOT / "api" / "openapi.json").get("info", {}).get("version")
    want = {"name": "@salsa/api", "version": api_version, "private": True, "type": "module"}
    for k, v in want.items():
        if pkg.get(k) != v:
            problem(f"web/packages/api/package.json's {k} is {pkg.get(k)!r}, not {v!r}")
    if pkg.get("exports") != {".": "./src/index.ts"}:
        problem(f"web/packages/api/package.json's exports are {pkg.get('exports')!r}, not {{'.': './src/index.ts'}}")
    if pkg.get("dependencies"):
        problem("web/packages/api/package.json has dependencies; it has none")
    if "typecheck" not in pkg.get("scripts", {}):
        problem("web/packages/api/package.json has no typecheck script")
    ts = load(API / "tsconfig.json")
    if ts.get("include") != ["src"]:
        problem("web/packages/api/tsconfig.json's include isn't [\"src\"]")
    for f in ("README.md", "src/index.ts", "src/api.ts"):
        if not (API / f).is_file():
            problem(f"web/packages/api/{f} is missing")
    head = text(API / "src" / "api.ts").splitlines()[:1]
    if head != ["// Generated by sdk/python/gen.py from api/openapi.json. Don't edit it: run just sdk-gen."]:
        problem(f"web/packages/api/src/api.ts's first line isn't the generator's header: {head!r}")


def app_files() -> None:
    for f in ("index.html", "tsconfig.json", "src/routes.ts", "src/api.ts", "src/tickets.ts", "src/sign-in.ts",
              "src/theme.ts", "src/messages/en.ts", "src/messages/index.ts", "src/ds/tokens.css"):
        if not (APP / f).is_file():
            problem(f"web/app/{f} is missing")
    if not (WEB / "vite.app.config.ts").is_file():
        problem("web/vite.app.config.ts is missing")
    if not (WEB / "scripts" / "messages-lint.mjs").is_file():
        problem("web/scripts/messages-lint.mjs is missing")
    html = text(APP / "index.html")
    if not re.search(r"<html[^>]*\blang=\"en\"", html):
        problem("web/app/index.html's <html> has no lang=\"en\"")
    scripts = re.findall(r"<script\b([^>]*)>(.*?)</script>", html, re.S | re.I)
    modules = [a for a, body in scripts if 'type="module"' in a and "src=" in a and not body.strip()]
    if len(modules) != 1 or len(scripts) != 1:
        problem(f"web/app/index.html has {len(scripts)} <script> elements; it has one module script with a src and nothing inline")
    if re.search(r"<style\b|\sstyle=", html, re.I):
        problem("web/app/index.html has an inline style")
    ts = load(APP / "tsconfig.json")
    if ts.get("include") != ["src"]:
        problem("web/app/tsconfig.json's include isn't [\"src\"]")
    css = text(APP / "src" / "ds" / "tokens.css")
    for theme in ("light", "dark"):
        m = re.search(r'\[data-theme="' + theme + r'"\][^{]*\{(.*?)\}', css, re.S)
        if not m:
            problem(f"web/app/src/ds/tokens.css has no [data-theme=\"{theme}\"] block")
            continue
        block = m.group(1)
        for name in TOKENS:
            if not re.search(re.escape(name) + r"\s*:", block):
                problem(f"web/app/src/ds/tokens.css's {theme} theme doesn't set {name}")
        if not re.search(r"color-scheme\s*:\s*" + theme, block):
            problem(f"web/app/src/ds/tokens.css's {theme} theme doesn't set color-scheme: {theme}")
    just = text(ROOT / "justfile")
    m = re.search(r"^sdk-gen:.*?(?=^\S)", just + "\nend:", re.S | re.M)
    if not m or "--lang typescript" not in m.group(0) or "web/packages/api/src/api.ts" not in m.group(0):
        problem("the justfile's sdk-gen recipe doesn't write web/packages/api/src/api.ts with --lang typescript")


def docs() -> None:
    doc = text(ROOT / "docs" / "design" / "web-app.md")
    heads = re.findall(r"^## (?:\d+\.\s*)?(.+?)\s*$", doc, re.M)
    at = [heads.index(s) if s in heads else -1 for s in SECTIONS]
    if -1 in at or at != sorted(at):
        problem(f"docs/design/web-app.md's sections are {heads}; want, in order, {SECTIONS}")
    home = text(ROOT / "docs" / "homelab.md")
    if not re.search(r"^#+ The web application\s*$", home, re.M):
        problem("docs/homelab.md has no section \"The web application\"")
    if "homelab.md#the-web-application" not in text(ROOT / "docs" / "guides" / "operator.md"):
        problem("docs/guides/operator.md doesn't link homelab.md#the-web-application")


def main() -> int:
    workspace()
    licences()
    api_package()
    app_files()
    docs()
    for p in problems:
        print(f"FAIL: {p}", file=sys.stderr)
    if problems:
        return 1
    print("ok: the app's layout, @salsa/api's package, the scripts, exact versions, licences and the docs")
    return 0


if __name__ == "__main__":
    sys.exit(main())
