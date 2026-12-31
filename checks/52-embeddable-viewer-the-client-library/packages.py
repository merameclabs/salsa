#!/usr/bin/env python3
"""Gate 52: the client package and its elements.

    python3 -I packages.py layout    # the workspace, the two package.json files, their tsconfigs
    python3 -I packages.py imports   # what each part of web/ may import
    python3 -I packages.py units     # `npm --prefix web test` runs every web unit test file
    python3 -I packages.py dist      # what `npm --prefix web run build` left in each package's dist/

Run from anywhere; paths are the repository's. Standard library only.
"""

from __future__ import annotations

import fnmatch
import json
import os
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WEB = ROOT / "web"
CLIENT = WEB / "packages" / "client"
ELEMENTS = WEB / "packages" / "elements"
VERSION = "0.2.0"
CLIENT_DIST = ("salsa-client.js", "net-worker.js", "display-worker.js", "codec-worker.js", "audio-worklet.js",
               "ghostty-vt.wasm", "salsa_codecs_bg.wasm")
ELEMENTS_DIST = ("salsa-elements.js", "salsa-lists.js")
# The list elements' tags, which @salsa/elements/lists (salsa-lists.js) defines.
LIST_TAGS = ("salsa-targets", "salsa-recordings", "salsa-confirmations")
# Every tag, which @salsa/elements' main entry (salsa-elements.js) defines.
MAIN_TAGS = ("salsa-terminal", "salsa-desktop", "salsa-player", "salsa-agent", *LIST_TAGS)
# The list elements Salsa's app never shows, which its build leaves out (vite.app.config.ts's
# __SALSA_ELEMENTS_CONFIRMATIONS__; 53.bundle.confirmations): its chunks define them no times.
APP_LEAVES_OUT = ("salsa-confirmations",)
SKIP_DIRS = {"node_modules", "dist", "codecs"}  # codecs/: wasm-bindgen's generated glue (`npm run codecs`)

# Import and export declarations, side-effect imports and dynamic imports, in TypeScript and JS.
SPEC = re.compile(
    r"""(?:\bimport\s*(?:type\s+)?[\w*{}\s,]*?\bfrom\s*|\bexport\s*(?:type\s+)?[\w*{}\s,]*?\bfrom\s*|\bimport\s*\(\s*|\bimport\s*)"""
    r"""["']([^"'\n]+)["']"""
)

problems: list[str] = []


def problem(text: str) -> None:
    problems.append(text)


def load(path: Path) -> dict:
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as e:
        problem(f"{path.relative_to(ROOT)}: {e}")
        return {}


def sources(root: Path, tests: bool | None = None):
    """The .ts files under `root`, without generated or installed ones; `tests` selects *.test.ts."""
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = [d for d in dirnames if d not in SKIP_DIRS]
        for name in filenames:
            if not name.endswith(".ts") or name.endswith(".d.ts"):
                continue
            is_test = name.endswith(".test.ts")
            if tests is None or tests == is_test:
                yield Path(dirpath) / name


def specifiers(path: Path) -> list[str]:
    text = path.read_text(encoding="utf-8")
    # Comments can quote imports; drop line and block comments first (strings rarely hold `//`).
    text = re.sub(r"/\*.*?\*/", "", text, flags=re.S)
    text = re.sub(r"(^|[^:'\"])//[^\n]*", r"\1", text)
    return [m.group(1) for m in SPEC.finditer(text)]


def inside(path: Path, spec: str, root: Path) -> bool:
    target = (path.parent / spec.split("?", 1)[0]).resolve()
    return target == root.resolve() or root.resolve() in target.parents


def layout() -> None:
    web = load(WEB / "package.json")
    spaces = web.get("workspaces")
    if not isinstance(spaces, list) or not {"packages/client", "packages/elements"} <= set(spaces):
        problem("web/package.json's workspaces don't name packages/client and packages/elements")
    deps = {**web.get("dependencies", {}), **web.get("devDependencies", {})}
    for gone in ("ghostty-web", "fzstd"):
        if gone in deps:
            problem(f"web/package.json still depends on {gone}: it is @salsa/client's")
    if deps.get("@salsa/client") != VERSION:
        problem(f"web/package.json doesn't depend on @salsa/client {VERSION}")
    for root, name, dist, want_deps in (
        (CLIENT, "@salsa/client", CLIENT_DIST[0], {"ghostty-web", "fzstd"}),
        (ELEMENTS, "@salsa/elements", ELEMENTS_DIST[0], {"@salsa/client"}),
    ):
        rel = root.relative_to(ROOT)
        pkg = load(root / "package.json")
        if pkg.get("name") != name or pkg.get("version") != VERSION:
            problem(f"{rel}/package.json isn't {name} {VERSION}")
        if pkg.get("private") is not True:
            problem(f"{rel}/package.json isn't private")
        if pkg.get("type") != "module":
            problem(f"{rel}/package.json's type isn't module")
        got = set(pkg.get("dependencies", {}))
        if got != want_deps:
            problem(f"{rel}/package.json's dependencies are {sorted(got)}, not {sorted(want_deps)}")
        if name == "@salsa/elements" and pkg.get("dependencies", {}).get("@salsa/client") != VERSION:
            problem(f"{rel}/package.json doesn't depend on @salsa/client {VERSION} exactly")
        exports = pkg.get("exports")
        if not isinstance(exports, dict) or "." not in exports:
            problem(f"{rel}/package.json has no exports['.']")
        elif f"./dist/{dist}" not in json.dumps(exports["."]):
            problem(f"{rel}/package.json's exports['.'] doesn't name ./dist/{dist}")
        # The package's sources by path, which web/src (the live view) imports single modules from.
        if name == "@salsa/client" and isinstance(exports, dict) and "./internal/*" not in exports:
            problem(f"{rel}/package.json has no exports['./internal/*']")
        # '.' and './lists' (the list elements without the sessions' code), and nothing else.
        if name == "@salsa/elements" and isinstance(exports, dict) and set(exports) != {".", "./lists"}:
            problem(f"{rel}/package.json exports other than '.' and './lists'")
        for script in ("build", "typecheck"):
            if script not in pkg.get("scripts", {}):
                problem(f"{rel}/package.json has no {script} script")
        files = pkg.get("files")
        if not isinstance(files, list) or "dist" not in files:
            problem(f"{rel}/package.json's files don't list dist")
        if not (root / "README.md").is_file():
            problem(f"{rel}/README.md is missing")
        ts = load(root / "tsconfig.json")
        inc = ts.get("include")
        if not isinstance(inc, list) or not inc or not all(str(i).startswith("src") for i in inc):
            problem(f"{rel}/tsconfig.json's include isn't its own src only")
        opts = ts.get("compilerOptions", {})
        if "paths" in opts or "references" in ts or "rootDirs" in opts:
            problem(f"{rel}/tsconfig.json reaches outside the package (paths, references or rootDirs)")
        if not any((root / "api").glob("*.api.d.ts")):
            problem(f"{rel}/api/ has no *.api.d.ts report")
    build = web.get("scripts", {}).get("build", "")
    for ws in ("@salsa/client", "@salsa/elements"):
        if ws not in build:
            problem(f"web/package.json's build script doesn't build {ws}")
    if build.find("@salsa/client") > build.find("@salsa/elements") >= 0:
        problem("web/package.json's build script builds @salsa/elements before @salsa/client")


def imports() -> None:
    allowed = {
        CLIENT / "src": lambda s: s in ("ghostty-web", "fzstd") or s.startswith("ghostty-web/"),
        ELEMENTS / "src": lambda s: s == "@salsa/client",
        WEB / "src": lambda s: s == "@salsa/client" or s.startswith("@salsa/client/internal/"),
    }
    for root, bare_ok in allowed.items():
        if not root.is_dir():
            problem(f"{root.relative_to(ROOT)} is missing")
            continue
        for path in sources(root):
            rel = path.relative_to(ROOT)
            test = path.name.endswith(".test.ts")
            for spec in specifiers(path):
                if spec.startswith("."):
                    # Tests may read fixtures elsewhere in the repository; code stays in its part.
                    if not test and not inside(path, spec, root):
                        problem(f"{rel} imports {spec!r}, outside {root.relative_to(ROOT)}")
                elif spec.startswith("node:"):
                    if not test:
                        problem(f"{rel} imports {spec!r}: node modules only in tests")
                elif not bare_ok(spec.split("?", 1)[0]) and not (test and spec.startswith("@salsa/client")):
                    problem(f"{rel} imports {spec!r}")
    for path in (WEB / "tests").rglob("*.ts"):
        if "node_modules" in path.parts:
            continue
        for spec in specifiers(path):
            if spec.startswith(".") and not inside(path, spec, WEB):
                problem(f"{path.relative_to(ROOT)} imports {spec!r}, outside web/")
    host = WEB / "examples" / "plain"
    for path in sorted(host.glob("*.js")) if host.is_dir() else []:
        for spec in specifiers(path):
            if not spec.startswith(".") and spec not in ("@salsa/client", "@salsa/elements"):
                problem(f"{path.relative_to(ROOT)} imports {spec!r}: the example uses only the two packages")


def units() -> None:
    web = load(WEB / "package.json")
    script = web.get("scripts", {}).get("test", "")
    globs = re.findall(r"""["']([^"']+\.test\.ts)["']""", script)
    if not globs:
        problem(f"web/package.json's test script names no quoted *.test.ts glob: {script!r}")
        return
    for root in (WEB / "src", *sorted((WEB / "packages").glob("*/src"))):
        for path in sources(root, tests=True):
            rel = path.relative_to(WEB).as_posix()
            if not any(glob_match(rel, g) for g in globs):
                problem(f"web/{rel} isn't run by web/package.json's test script ({globs})")


def glob_match(path: str, glob: str) -> bool:
    """Node's glob: `**/` matches zero or more directories, `*` within one."""
    rx = ""
    i = 0
    while i < len(glob):
        if glob.startswith("**/", i):
            rx += "(?:[^/]+/)*"
            i += 3
        elif glob[i] == "*":
            rx += "[^/]*"
            i += 1
        else:
            rx += re.escape(glob[i])
            i += 1
    return re.fullmatch(rx, path) is not None or fnmatch.fnmatch(path, glob)


def bare(js: str) -> set[str]:
    out = set()
    for m in SPEC.finditer(js):
        s = m.group(1)
        if not re.match(r"(\./|\.\./|/|data:|blob:|https?:)", s):
            out.add(s)
    return out


def relative(js: str) -> set[str]:
    """The files `js` imports by a relative path."""
    return {m.group(1) for m in SPEC.finditer(js) if re.match(r"\.{1,2}/", m.group(1))}


def defines(js: str, tag: str) -> int:
    """How many times `js` defines the custom element `tag`."""
    return len(re.findall(r"""customElements\.define\(\s*["'`]""" + re.escape(tag) + r"""["'`]""", js))


def lists_once(main: str, lists: str, app: list[tuple[str, str]]) -> list[str]:
    """What is wrong when the package's entries or the app don't hold the list elements as they
    should: `main` (salsa-elements.js) is one self-contained file, which imports no file of its own
    (only @salsa/client, by name: `dist()`) and defines each of the seven tags once; `lists`
    (salsa-lists.js) imports nothing and defines each list tag once; and the app's chunks (`app`:
    name and text) define each list tag once, but those it leaves out (APP_LEAVES_OUT), which they
    define no times. The main entry imports no ./salsa-lists.js: it is one file a host serves
    alone, and the app, whose home loads the lists and whose sessions the main entry, bundles the
    package's sources (web/vite.app.config.ts) to carry them once."""
    wrong = []
    if relative(lists) or bare(lists):
        wrong.append(f"salsa-lists.js imports {sorted(relative(lists) | bare(lists))}: it imports nothing")
    if relative(main):
        wrong.append(f"salsa-elements.js imports the files {sorted(relative(main))}: it is one file, which a host serves alone")
    for tag in MAIN_TAGS:
        if defines(main, tag) != 1:
            wrong.append(f"salsa-elements.js defines <{tag}> {defines(main, tag)} times, not once")
    for tag in LIST_TAGS:
        if defines(lists, tag) != 1:
            wrong.append(f"salsa-lists.js defines <{tag}> {defines(lists, tag)} times, not once")
        chunks = [name for name, text in app for _ in range(defines(text, tag))]
        if tag in APP_LEAVES_OUT:
            if chunks:
                wrong.append(f"the app's chunks define <{tag}>, which the app leaves out: {chunks}")
        elif len(chunks) != 1:
            wrong.append(f"the app's chunks define <{tag}> {len(chunks)} times, not once: {chunks}")
    return wrong


def dist() -> None:
    for root, names, may in ((CLIENT, CLIENT_DIST, set()), (ELEMENTS, ELEMENTS_DIST, {"@salsa/client"})):
        rel = root.relative_to(ROOT)
        for name in names:
            f = root / "dist" / name
            if not f.is_file() or f.stat().st_size == 0:
                problem(f"{rel}/dist/{name} is missing or empty (00.web.build makes it)")
        for f in sorted((root / "dist").glob("*.js")):
            extra = bare(f.read_text(encoding="utf-8", errors="replace")) - may
            if extra:
                problem(f"{rel}/dist/{f.name} imports bare specifiers {sorted(extra)}")
    elements = ELEMENTS / "dist" / "salsa-elements.js"
    if elements.is_file() and "@salsa/client" not in bare(elements.read_text(encoding="utf-8", errors="replace")):
        problem("web/packages/elements/dist/salsa-elements.js doesn't import @salsa/client (it bundled it)")
    # Each shadow root's style is minified, as the app's build writes it (web/scripts/shadow-css.ts,
    # in build-package.mjs: 0.9 kB of elements_js_kb), and the styles are side by side (0.5 kB).
    for name in ELEMENTS_DIST:
        f = ELEMENTS / "dist" / name
        if not f.is_file():
            continue
        js = f.read_text(encoding="utf-8", errors="replace")
        # A style's text is where it is read, or in a variable of the file's top that the call
        # names (the build writes the styles side by side there: shadow-css.ts).
        styles = re.findall(r"\.replaceSync\(`([^`]*)`\)", js)
        for var in re.findall(r"\.replaceSync\(([\w$]+)\)", js):
            text = re.search(r"(?<![\w$.])" + re.escape(var) + r"=`([^`]*)`", js)
            if text is None:
                problem(f"web/packages/elements/dist/{name} hands `{var}` to replaceSync, which is no variable of a style's text: how do the elements write them now?")
            else:
                styles.append(text.group(1))
        if not styles:
            problem(f"web/packages/elements/dist/{name} has no `.replaceSync(`…`)` style: how do the elements write them now?")
        elif any("\n" in css for css in styles):
            problem(f"web/packages/elements/dist/{name} has a shadow root's style as written, line breaks and all: build-package.mjs minifies them (web/scripts/shadow-css.ts)")
    lists = ELEMENTS / "dist" / "salsa-lists.js"
    if elements.is_file() and lists.is_file():
        app = [(f.name, f.read_text(encoding="utf-8", errors="replace")) for f in sorted((WEB / "dist" / "app" / "assets").glob("*.js"))]
        for wrong in lists_once(elements.read_text(encoding="utf-8", errors="replace"), lists.read_text(encoding="utf-8", errors="replace"), app):
            problem(f"web/packages/elements/dist: {wrong}")
    # The old page's build (web/dist/assets), which must not have held a package's dist file, went
    # with the page; the app bundles the packages by design.
    if (WEB / "dist" / "assets").exists():
        problem("web/dist/assets is the old page's build, which went with the old page")
    # ghostty-web's module carries its WebAssembly again as a base64 data: URL, which nothing here
    # loads; the builds leave it out (web/scripts/ghostty-wasm.ts). The app's chunks are built
    # from the client's dist.
    built = [*(CLIENT / "dist").glob("*.js"), *(WEB / "dist" / "app" / "assets").rglob("*.js")]
    for f in sorted(built):
        if re.search(r"data:application/wasm;base64,[A-Za-z0-9+/=]{64}", f.read_text(encoding="utf-8", errors="replace")):
            problem(f"{f.relative_to(ROOT)} embeds a WebAssembly module as base64 (ghostty-web's unused copy)")
    if len(built) < 7:
        problem(f"only {len(built)} built .js files were read for an embedded WebAssembly module (00.web.build makes them)")


def main() -> int:
    modes = {"layout": layout, "imports": imports, "units": units, "dist": dist}
    if len(sys.argv) != 2 or sys.argv[1] not in modes:
        print("usage: python3 -I packages.py layout|imports|units|dist", file=sys.stderr)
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
