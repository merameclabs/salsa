#!/usr/bin/env python3
"""The old page's tests, listed: none gone, none skipped, and none of a moved file opening the old
page.

old-page-tests.txt, beside this, lists the old page's spec files and their tests as they were when
the work of moving them to the app began. A file marked `moved` runs against the app; one marked
`never-old-page` never opened the old page (its pages are another host's, as an embedder's or an
MCP Apps host's), and is held to the same rule. This fails:

- when a listed test is gone: Playwright's list of the suite has no test of that title in that file;
- when one is skipped: Playwright expects it to be skipped (or to fail), or the e2e directory reaches
  for a skip at all: `.skip`, `.fixme`, `.fail` or `.only` on anything (`test.skip(…)`, a test's
  `testInfo.skip(…)` and `test.info().fixme(…)` at run time, `const s = test.skip`), those names
  in brackets, or taken out of an object (`const { skip } = testInfo`);
- when the old page is back (it was removed): web/index.html, a file of web/src/ but
  the lite viewer's web/src/live-view/, or a test under web/tests/ (the vision demo's too) that
  names its hook in code;
- when a moved file (or a `never-old-page` one) opens the old page: it, or a helper it imports (named, as a namespace
  `import * as h`, by default or by `import(…)`, and what those helpers use in turn), names the old
  page's hook (`window.__salsaTest`), a test id only the old page has (old-page-ids.txt's, which
  web/index.html and web/src/ named until they went, less the app's, the client packages' and the
  lite viewer's), or uses a server's root
  (`salsaUrl()`, `loginUrl()`, `blackholeUrl()`, `authUrl()`, `process.env.SALSA_…URL`), or a name
  that holds one (`const u = salsaUrl()`, a parameter `base = salsaUrl()`), anywhere but in the
  app's URL: an argument of `appUrl`, `joinUrl`, `openTarget` or `openAppShell`, `${root}/app…`,
  `${root}/api/…`, the server's own routes (`${root}/auth/…`, `/oauth/…`, `/mcp`), or an `origin:`. That is a whitelist, so a root carried through a variable, a
  constant or a function's return to a `goto` fails.

The last is read from the source: it is a guard against a moved file slipping back, and the e2e
check, which runs the moved files against the app, is the proof.

    old-page-ids.txt            the old page's test ids, kept when its files went
    old-page-tests.py           the check
    old-page-tests.py --write   rewrites the list from the suite, keeping each file's mark (for a
                                file the old page gains; a test it loses is a failure to fix first)
"""

from __future__ import annotations

import json
import re
import subprocess
import sys
from dataclasses import dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WEB = ROOT / "web"
E2E = WEB / "tests" / "e2e"
LIST = Path(__file__).resolve().parent / "old-page-tests.txt"
IDS = Path(__file__).resolve().parent / "old-page-ids.txt"


SKIP_WORDS = r"(?:skip|fixme|fail|only)"
SKIPS = re.compile(
    r"(?:\?\.|\.)\s*" + SKIP_WORDS + r"\b(?!\s*:)"  # test.skip(…), testInfo.skip(…), test.info()?.fixme, = test.skip
    r"|\[\s*['\"`]" + SKIP_WORDS + r"['\"`]\s*\]"  # testInfo['skip']
    r"|\{[^{}]*\b" + SKIP_WORDS + r"\b[^{}]*\}\s*=(?![=>])"  # const { skip } = testInfo
)
HOOK = re.compile(r"__salsaTest\b")
# A server's root: the helpers that give one (not their own declarations), or the variables they read.
ROOT_HELPERS = ("salsaUrl", "loginUrl", "blackholeUrl", "authUrl")
ROOT_USE = re.compile(
    r"(?<![\w.])(?<!function )(?:" + "|".join(ROOT_HELPERS) + r")\(\)"
    r"|process\.env(?:\.SALSA_\w*URL\b|\[\s*['\"`]SALSA_\w*URL['\"`]\s*\])"
)
# What follows a root (`${root}/…`) that opens no page of the old one: the app, the contract's API,
# and the server's own routes, which answer data or send the browser to the app (sign-in's
# `/auth/…`, OAuth's `/oauth/…`, which leads to the app's consent page, and MCP's `/mcp`).
SERVER_PATHS = r"(?:api/|app(?![\w-])|auth/|oauth/|mcp(?![\w-]))"
# The app's URL makers: a root as their argument is the app's (their own bodies are held to this too).
APP_URL_CALLS = ("appUrl", "joinUrl", "openTarget", "openAppShell")
TEST_ID = re.compile(r"""getByTestId\(\s*(['"`])([^'"`$]*)(\$\{)?""")
ATTR_ID = re.compile(r"""data-testid=\\?["']([^"'\\$]*)(\$\{)?""")


# A file's marks: moved to the app, or never on the old page. Both are held to the same rule.
MARKS = ("moved", "never-old-page")


def fail(message: str) -> None:
    print(f"FAIL: {message}", file=sys.stderr)


def header() -> list[str]:
    """The list's own header: its comment and blank lines before the first file."""
    lines = []
    for line in LIST.read_text().splitlines():
        if line.strip() and not line.startswith("#"):
            break
        lines.append(line)
    return lines


def read_list() -> dict[str, dict]:
    files: dict[str, dict] = {}
    current = None
    for n, line in enumerate(LIST.read_text().splitlines(), 1):
        if line.startswith("#") or line.strip() == "":
            continue
        if line.startswith("  "):
            if current is None:
                raise SystemExit(f"{LIST.name}:{n}: a title before any file")
            current["titles"].append(line[2:])
            continue
        words = line.split()
        if len(words) not in (1, 2) or (len(words) == 2 and words[1] not in MARKS) or not words[0].endswith(".spec.ts"):
            raise SystemExit(f"{LIST.name}:{n}: not `FILE`, `FILE moved` or `FILE never-old-page`: {line!r}")
        mark = words[1] if len(words) == 2 else None
        current = files.setdefault(words[0], {"mark": mark, "titles": []})
    return files


def suite() -> dict[str, list[dict]]:
    """Playwright's list of the suite: each file's tests, with the title path, the expected status
    and the annotations."""
    run = subprocess.run(
        ["npx", "playwright", "test", "--list", "--reporter=json"], cwd=WEB, capture_output=True, text=True, check=False
    )
    if run.returncode != 0:
        raise SystemExit(f"playwright --list failed:\n{run.stderr}")
    out: dict[str, list[dict]] = {}

    def walk(s: dict, path: list[str]) -> None:
        for spec in s.get("specs", []):
            for t in spec["tests"]:
                out.setdefault(spec["file"], []).append(
                    {
                        "title": " › ".join([*path, spec["title"]]),
                        "status": t.get("expectedStatus"),
                        "annotations": [a.get("type") for a in t.get("annotations", [])],
                    }
                )
        for child in s.get("suites", []):
            walk(child, path if child.get("file") == child.get("title") else [*path, child["title"]])

    for s in json.loads(run.stdout)["suites"]:
        walk(s, [])
    return out


def ids_in(paths: list[Path], patterns: list[re.Pattern]) -> set[str]:
    found: set[str] = set()
    for p in paths:
        text = p.read_text(errors="replace")
        for pattern in patterns:
            found.update(m.group(1) for m in pattern.finditer(text))
    return found


def files(root: Path, *globs: str, skip: tuple[str, ...] = ()) -> list[Path]:
    out = []
    for g in globs:
        out += [p for p in root.glob(g) if "node_modules" not in p.parts and "dist" not in p.parts and not any(s in str(p) for s in skip)]
    return out


def old_page_ids() -> tuple[set[str], set[str]]:
    """The test ids, and the prefixes of made ones (`target-${name}`), that only the old page has:
    old-page-ids.txt's (the page's files are gone), less those the app, the packages and the lite
    viewer name."""
    literal = [
        re.compile(r"""data-testid=["']([a-z][a-z0-9-]*)["']"""),
        re.compile(r"""testid'\]\s*=\s*['"]([a-z][a-z0-9-]*)['"]"""),
        re.compile(r"""\[data-testid=["']([a-z][a-z0-9-]*)["']\]"""),
    ]
    named = [w for w in (line.strip() for line in IDS.read_text().splitlines()) if w and not w.startswith("#")]
    old = {w for w in named if not w.endswith("*")}
    old_prefixes = {w[:-1] for w in named if w.endswith("*")}
    shared = [
        *files(WEB / "app" / "src", "**/*.ts", "**/*.tsx"),
        *files(WEB / "packages", "*/src/**/*.ts"),
        *files(WEB / "src" / "live-view", "**/*.ts"),
        WEB / "live-view.html",
    ]
    kept = ids_in(
        shared,
        [
            *literal,
            re.compile(r"""(?:testId|testid|data-testid)\]?\s*[:=]\s*\{?\s*['"`]([a-z][a-z0-9-]*)['"`]"""),
        ],
    )
    return old - kept, old_prefixes


MODULE = r"""(?P<q>['"`])\./(?P<module>[\w.-]+?)(?:\.[jt]s)?(?P=q)"""
STATIC = re.compile(r"\b(import|export)\s+((?:[^;'\"`]|\n)*?)\s*\bfrom\s*" + MODULE)
DYNAMIC = re.compile(r"\bimport\s*\(\s*" + MODULE + r"\s*\)")


@dataclass
class Imports:
    """What a module takes from the e2e directory's helpers (not specs), by the helper's file."""

    names: dict[str, tuple[str, str]] = field(default_factory=dict)  # local name → (file, its name there)
    spaces: dict[str, str] = field(default_factory=dict)  # `import * as h`, a default import: h → file
    whole: set[str] = field(default_factory=set)  # import('./x.ts'): every export of the file
    stars: list[str] = field(default_factory=list)  # export * from './x.ts'


def imports(text: str) -> Imports:
    out = Imports()
    for m in STATIC.finditer(text):
        kind, clause, file = m.group(1), m.group(2).strip(), f"{m.group('module')}.ts"
        if file.endswith(".spec.ts"):
            continue
        if kind == "export" and clause.startswith("*"):
            out.stars.append(file)
            continue
        named = re.search(r"\{([^}]*)\}", clause)
        for item in named.group(1).split(",") if named else []:
            item = item.strip().removeprefix("type ").strip()
            if item:
                theirs, _, mine = (w.strip() for w in item.partition(" as "))
                out.names[mine or theirs] = (file, theirs)
        rest = re.sub(r"\{[^}]*\}", "", clause).replace(",", " ").split()
        rest = [w for w in rest if w not in ("type", "*", "as")]
        for alias in rest:  # `* as h`, or a default import `h`
            out.spaces[alias] = file
    for m in DYNAMIC.finditer(text):
        if not m.group("module").endswith(".spec"):
            out.whole.add(f"{m.group('module')}.ts")
    return out


def helpers() -> tuple[dict[str, dict[str, str]], dict[str, Imports]]:
    """Each helper file's exported functions and constants (their bodies), and its imports."""
    bodies: dict[str, dict[str, str]] = {}
    taken: dict[str, Imports] = {}
    start = re.compile(r"^export (?:async )?(?:function\*?|const|let|class) (\w+)", re.M)
    for p in sorted(E2E.glob("*.ts")):
        if p.name.endswith(".spec.ts"):
            continue
        text = p.read_text()
        marks = list(start.finditer(text))
        bodies[p.name] = {m.group(1): text[m.start() : (marks[k + 1].start() if k + 1 < len(marks) else len(text))] for k, m in enumerate(marks)}
        taken[p.name] = imports(text)
    return bodies, taken


def spans(text: str, call: re.Pattern) -> list[tuple[int, int]]:
    """Where each call's arguments are: from after its `(` to its matching `)`."""
    out = []
    for m in call.finditer(text):
        depth, i = 1, m.end()
        while i < len(text) and depth > 0:
            depth += {"(": 1, ")": -1}.get(text[i], 0)
            i += 1
        out.append((m.end(), i - 1))
    return out


APP_CALL = re.compile(r"(?<![\w.])(?:" + "|".join(APP_URL_CALLS) + r")\s*\(")
TAKES = re.compile(r"(?:\b(?:const|let|var)\s+)?(?<![\w.])(\w+)\s*(?::\s*[\w<>\[\]|. ]+)?=\s*$")


def root_faults(text: str) -> list[str]:
    """Each use of a server's root, or of a name that holds one, outside the app's URL."""
    app = spans(text, APP_CALL)
    holders: set[str] = set()
    while True:
        uses = [(m.start(), m.end()) for m in ROOT_USE.finditer(text)]
        if holders:
            name = re.compile(r"(?<![\w.$])(?:" + "|".join(sorted(holders)) + r")\b")
            for m in name.finditer(text):
                after, before = text[m.end() :], text[: m.start()].rstrip()
                if re.match(r"\s*=(?![=>])", after):
                    continue  # it is given a value (that value is a use of its own)
                if re.match(r"\s*\??\s*:", after) and not before.endswith("?"):
                    continue  # a key or a parameter's type, not the value of `c ? u : …`
                uses.append((m.start(), m.end()))
        found, faults = set(), []
        for s, e in sorted(uses):
            before, after = text[max(0, s - 200) : s], text[e:]
            taken = TAKES.search(before)
            if taken and re.match(r"\s*[;,)\n]", after):
                found.add(taken.group(1))  # `const u = salsaUrl();`, a parameter's `base = salsaUrl()`
                if re.search(r"\bexport\s+(?:const|let|var)\s+\w+[^=]*=\s*$", before):
                    faults.append(f"exports a server's root: {taken.group(1)}")  # its users would hold it unseen
            elif any(a <= s and e <= b for a, b in app):
                pass
            elif before.endswith("${") and re.match(r"\}/" + SERVER_PATHS, after):
                pass
            elif re.search(r"\borigin\s*:\s*$", before):
                pass
            else:
                line = text[text.rfind("\n", 0, s) + 1 : (text.find("\n", e) + 1 or len(text) + 1) - 1].strip()
                faults.append(f"uses a server's root outside the app's URL: {line}")
        if found <= holders:
            return faults
        holders |= found


COMMENT = re.compile(r"/\*.*?\*/|(?<![:'\"`\w\\])//[^\n]*", re.S)


def code(text: str) -> str:
    """`text` without its comments (each kept as a space): a comment opens no page."""
    return COMMENT.sub(" ", text)


def own_faults(text: str, ids: set[str], prefixes: set[str], roots: bool = True) -> list[str]:
    """What in `text` is the old page's. `roots=False` for a root helper's own body, which reads the
    server's root from the environment: what it gives is held to the rule where it is used."""
    faults = []
    text = code(text)
    if HOOK.search(text):
        faults.append("names the old page's hook, window.__salsaTest")
    for m in [*TEST_ID.finditer(text), *ATTR_ID.finditer(text)]:
        value, made = (m.group(2), m.group(3)) if m.re is TEST_ID else (m.group(1), m.group(2))
        if made is None and value in ids:
            faults.append(f"names the old page's test id {value!r}")
        elif made is not None and value in prefixes:
            faults.append(f"names the old page's test ids {value}…")
    return faults + (root_faults(text) if roots else [])


Helpers = tuple[dict[str, dict[str, str]], dict[str, Imports]]


def opens_old_page(spec: Path, ids: set[str], prefixes: set[str], helper: Helpers) -> list[str]:
    bodies, taken = helper
    text = spec.read_text()
    faults = own_faults(text, ids, prefixes)

    def resolve(file: str, name: str, depth: int = 0) -> tuple[str, str] | None:
        """Where `name`, as `file` knows it, is defined: in the file, or a helper it takes it from."""
        if depth > 8:
            return None
        if name in bodies.get(file, {}):
            return file, name
        imp = taken.get(file, Imports())
        if name in imp.names:
            return resolve(*imp.names[name], depth + 1)
        for star in imp.stars:
            found = resolve(star, name, depth + 1)
            if found:
                return found
        return None

    def everything(file: str, depth: int = 0) -> list[tuple[str, str]]:
        imp = taken.get(file, Imports())
        out = [(file, n) for n in [*bodies.get(file, {}), *imp.names]]
        return out + ([x for star in imp.stars for x in everything(star, depth + 1)] if depth < 8 else [])

    def uses(file: str, body: str, imp: Imports) -> list[tuple[str, str]]:
        """What `body` (in `file`, with imports `imp`) takes from the helpers: each name it imports
        or the file defines that it mentions, each `h.name` of a namespace (all of its file when `h`
        is used another way), and every export of a file it imports with `import(…)`."""
        out: list[tuple[str, str]] = []
        body = STATIC.sub(" ", code(body))  # an import line is no use of what it imports
        for word in set(re.findall(r"(?<![\w.$])(\w+)\b", body)):
            if word in imp.names:
                out.append(imp.names[word])
            elif word in bodies.get(file, {}):
                out.append((file, word))
        for alias, where in imp.spaces.items():
            for m in re.finditer(r"(?<![\w.$])" + re.escape(alias) + r"\b(\s*\??\.\s*(\w+))?", body):
                out += [(where, m.group(2))] if m.group(2) else everything(where)
        for where in imports(body).whole | imp.whole:
            out += everything(where)
        return out

    # Each helper the spec takes, and what those helpers use in turn, transitively.
    spec_imports = imports(text)
    seen: set[tuple[str, str]] = set()
    todo = [*spec_imports.names.values(), *uses("", text, Imports(spaces=spec_imports.spaces, whole=spec_imports.whole))]
    while todo:
        file, name = todo.pop()
        found = resolve(file, name)
        if found is None or found in seen:
            continue
        seen.add(found)
        body = bodies[found[0]][found[1]]
        faults += [f"through {name} ({found[0]}: {found[1]}): {f}" for f in own_faults(body, ids, prefixes, roots=found[1] not in ROOT_HELPERS)]
        todo += [u for u in uses(found[0], body, taken.get(found[0], Imports())) if u != found]
    return faults


def page_left(web: Path) -> list[str]:
    """What is left of the old page: its page, a source of its beside the lite
    viewer's, or a test (any file under web/tests, the vision demo's too) that names its hook."""
    faults = []
    if (web / "index.html").exists():
        faults.append("web/index.html is back: the old page was removed")
    src = web / "src"
    for p in sorted(src.rglob("*")) if src.is_dir() else []:
        if p.is_file() and "live-view" not in p.relative_to(src).parts:
            faults.append(f"{p.relative_to(web.parent)} is the old page's: web/src holds the lite viewer alone")
    for p in sorted((web / "tests").rglob("*.ts")):
        if "node_modules" not in p.parts and HOOK.search(code(p.read_text())):
            faults.append(f"{p.relative_to(web.parent)} names the old page's hook, window.__salsaTest")
    return faults


def main() -> int:
    write = sys.argv[1:] == ["--write"]
    listed = read_list()
    tests = suite()
    if write:
        lines = header()
        for file in sorted(f for f in tests if not f.startswith("app-")):
            mark = listed.get(file, {}).get("mark")
            lines.append(f"{file}{'' if mark is None else ' ' + mark}")
            lines += [f"  {t['title']}" for t in tests[file]]
        LIST.write_text("\n".join(lines) + "\n")
        print(f"wrote {LIST.relative_to(ROOT)}")
        return 0

    bad = 0
    count = 0
    for file, entry in listed.items():
        have = {t["title"]: t for t in tests.get(file, [])}
        for title in entry["titles"]:
            count += 1
            t = have.get(title)
            if t is None:
                fail(f"{file}: the test {title!r} is gone")
                bad += 1
            elif t["status"] != "passed" or {"skip", "fixme", "fail"} & set(t["annotations"]):
                fail(f"{file}: the test {title!r} is skipped (expected {t['status']}, {t['annotations']})")
                bad += 1
    for p in sorted(E2E.glob("*.ts")):
        text = p.read_text()
        for m in SKIPS.finditer(text):
            n = text.count("\n", 0, m.start()) + 1
            fail(f"{p.name}:{n}: skips or focuses a test: {text.splitlines()[n - 1].strip()}")
            bad += 1
    for fault in page_left(WEB):
        fail(fault)
        bad += 1
    ids, prefixes = old_page_ids()
    helper = helpers()
    for file, entry in listed.items():
        if entry["mark"] is None:
            continue
        for fault in opens_old_page(E2E / file, ids, prefixes, helper):
            fail(f"{file} is marked {entry['mark']}, but opens the old page: {fault}")
            bad += 1
    files = {m: sum(e["mark"] == m for e in listed.values()) for m in MARKS}
    titles = {m: sum(len(e["titles"]) for e in listed.values() if e["mark"] == m) for m in MARKS}
    unmarked = sorted(f for f, e in listed.items() if e["mark"] is None)
    if bad:
        return 1
    print(
        f"ok: {count} tests in {len(listed)} files listed; {files['moved']} files ({titles['moved']} tests) moved to the app, "
        f"{files['never-old-page']} files ({titles['never-old-page']} tests) never on the old page; unmarked: {', '.join(unmarked) or 'none'}"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
