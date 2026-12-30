#!/usr/bin/env python3
"""The e2e tests a change can break without editing them: the tests that pin what it changes.

`e2e.changed` (e2e.sh) runs the spec files a change adds or edits. A spec it doesn't edit can still
pin what it changes: target_list's keys (`['kind', 'name']`), a test hook's members, the runner's
tool list, a row's words. Such a test would fail only in a run of the whole suite, after the
change merged. This names those
tests, by rules that read the change's diff and the spec files' text, with no build:

- **lists:** a hunk of the diff (any file's but a spec's or a doc's) whose quoted names change (one
  added, removed, renamed or moved), and a list literal in a spec, of two or more quoted strings,
  that holds two or more of the names on the hunk's changed lines (and the list's lines beside
  them), at least half of its own items. The list pins the one the hunk changed
  (`toEqual(['shell', 'read_file', …])` against runs.sh's, `['kind', 'name']` against the API's
  `required`). An object's keys (`"name": …`) are its shape, not a list, and count for nothing.
- **family:** a quoted name the change adds to a product source (not one its hunk had, nor one the
  change removes elsewhere: a move), and a spec's list of FAMILY or more names that doesn't hold
  it, of which FAMILY or more and at least half start with a prefix of the name that ends at a
  separator (`-_.:/`) and is FAMILY_PREFIX characters or more: the list enumerates a family the
  change grew. The Session menu gained `app-session-menu-pointer-lock`, pushed among its items
  over 90 lines of session.tsx, which no hunk shows beside it; desktop-keyboard.spec.ts pinned
  the menu's `app-session-menu-*` ids exactly, and failed after the merge.
- **gone:** a quoted string of five or more characters that the change removes from the product's
  sources (not a test's, a check's or a doc's), that no line it adds has, and that no product source
  has after it: a spec that still has it in a string expects what is gone (a label, a key, a test
  id's start). A template literal gives its pieces between `${…}`.
- **modules:** a module of web/'s app or packages that the change edits, whose name (`typeahead`,
  `castEngine`) a spec's code calls, in at most MODULE_FILES spec files: the test hook's view of
  that module (`typeahead(page)`), whose tests read what it does.
- **pictures:** a source the app draws from (PICTURE: the app's own, and the elements an embedder
  gets), and every test that takes one of the guides' pictures (`guideShot(`) or compares the page
  with a committed baseline (Playwright's `toHaveScreenshot(`: the gallery's), which fails when
  what the app shows has changed under it. A label, a field, a help line or a gap is in some
  picture, and no string or name of the change says which: the guides' pictures went stale that way (admin-provider.png,
  admin-new-target.png twice), each after a change that edited web/app/src, and the gallery's
  baselines after the operations page put a link in the app's nav. About a third of all changes
  edit one; the tests take about 25 s (the guides' walk 13 s, the gallery's a few, the embed
  examples' few).
- **operations:** an operation of api/openapi.json whose answer the change alters (its success
  statuses, a status it answers no more, or a success's body as the operation writes it, a schema's `$ref` by its name; not its words, a
  member a shared schema gains, nor an error's body, the shared problem), and each test that
  calls it: its path in a string (`${url}/api/v1/admin/users/`, or
  from the API's root, `'/admin/users/x'`) with its method named within OP_WINDOW lines in the
  same test (GET, the default, when none is), or its operationId or the client's method
  (`adminUserDelete(`). DELETE /admin/users/{id} came to answer 200 and a body, not 204, and
  app-admin-roles.spec.ts still asserted 204.
- **fixtures:** a schema of api/openapi.json that gains a required member, and an object a spec
  writes out with FIXTURE or more of the members it required before, and FIXTURE_SHARE of them, but
  not the new one: an answer the test makes itself, as the server no longer gives it. The API's own
  types say it of the unit tests' objects; a spec's are often `Record<string, unknown>`. A run came
  to require failed_step, and the Runs list broke on app-runs-ended.spec.ts's runs, which lack it:
  no gate ran that test for a day. An object with a spread (`...run`) may have it from there, and
  is left out.
- **keyboard:** a line the change adds to the app's or the elements' code that opens a focusable
  control (FOCUSABLE: a button, a link, an input, the design system's Button or Field, a tabIndex,
  a DOM's `createElement('button')`), not a line it only re-indents, and each test that presses Tab
  or Shift+Tab and names one of the NEIGHBOURS test ids nearest the control on each side in its
  file, which the change doesn't add: a walk past the control's place, whose order it changed.
  A press in a helper outside every test (`pressTo(page, 'Tab', id)`) is the walk of each test
  that calls it. Ask, put between Agent and Full screen, broke three walks
  from Full screen back to Agent, and Follow along after Take over the
  marks' Tab from Take over to a mark's X. The tip the person's hand wins added over the desktop's corner has a
  dismiss button beside the first-visit tip's, which the marks' test names.

Each is narrowed to the test that holds the match (`FILE:LINE`, which Playwright runs alone), or
the whole file when the match is outside every test. `e2e_pins.py select` prints them, one a line,
after a `#` line that says why each; `backtest` runs the rules over main's merges.

`e2e_pins.py failed LOG` is e2e.sh's too: the spec files whose tests failed in a Playwright run's
log (its list reporter's summary), one a line, or nothing and exit 1 when the log can't say all of
them (no summary, an error outside the tests, tests that didn't run).

test_e2e_pins.py holds the rules, and the merges they would have saved (each change recorded in
testdata/pins/e2e/); checks/scratch/e2e-check.sh holds how e2e.sh runs what they pick.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from dataclasses import dataclass, field
from pathlib import Path

SPEC_DIR = "web/tests/e2e/"
NAME = re.compile(r"[A-Za-z_][A-Za-z0-9_.:-]*\Z")  # a quoted name: a key, a tool, a member, an id
LIST = re.compile(r"""\[\s*((?:'[^'\\\n]*'|"[^"\\\n]*")(?:\s*,\s*(?:'[^'\\\n]*'|"[^"\\\n]*"))+)\s*,?\s*\]""")
ITEM = re.compile(r"""'([^'\\\n]*)'|"([^"\\\n]*)\"""")
ITEM_LINE = re.compile(r"""\s*(?:(?:'[^'\\\n]*'|"[^"\\\n]*")\s*,?\s*)+\Z""")  # a list's items, alone on a line
TEST_CALL = re.compile(r"\btest(?:\.(?:only|fixme|fail|slow|describe(?:\.(?:serial|parallel|only))?))?\(")
GONE_MIN = 5
# A module of the app or a package of web/ whose name a spec's code calls (`typeahead(page)`, the
# hook's view of it): its name in more spec files than this is a common word, not a module's.
MODULE = re.compile(r"web/(app|packages/[\w-]+)/src/.*(?<!\.test)\.tsx?\Z")
MODULE_FILES = 3
# What the app draws from: a change here can make a guide's picture stale, or a baseline (the
# `pictures` rule): a guide's picture (`guideShot(`), or Playwright's against a committed baseline.
PICTURE = re.compile(r"web/(app|packages/elements)/src/.*(?<!\.test)\.(tsx?|css)\Z")
SHOT = re.compile(r"(?<![\w.$])guideShot\s*\(|(?<=\.)(toHaveScreenshot)\s*\(")
# Product sources, whose strings a test may expect. Not tests, checks or docs: a string removed from
# those is a test's own change.
NOT_PRODUCT = re.compile(r"(^|/)(tests?|checks|testdata|fuzz|benches|examples)/|^(docs|tools|sdk|vendor)/|"
                         r"\.md$|(^|[/_])tests?\.rs$|\.test\.ts$|^web/(scripts|tests)/")
PRODUCT_PATHS = ["crates", "web", "api"]
# A family: a spec's list of FAMILY or more names, of which FAMILY or more (and half) share a
# name's prefix that ends at a separator, of FAMILY_PREFIX characters or more.
FAMILY = 3
FAMILY_PREFIX = 8
SEPARATORS = "-_.:/"
# The API's operations, and the methods a spec names one by.
OPENAPI = "api/openapi.json"
METHODS = ("get", "put", "post", "delete", "patch")
OP_WINDOW = 5  # lines around a path's mention where its method is named
HUNK_START = re.compile(r"@@ -\d+(?:,\d+)? \+(\d+)")
# A line that opens a focusable control (the `keyboard` rule), in the app's or the elements' code:
# an element a Tab stops at, the design system's that render one, a tabIndex, a DOM's own.
FOCUSABLE = re.compile(r"<(?:button|a|input|select|textarea|summary)(?=[\s>/]|\Z)|"
                       r"<(?:Button|Field|Select|Menu|RowMenu|RadioGroup|CheckboxGroup|TextArea|Tabs)(?=[\s>/]|\Z)|"
                       r"\btab[iI]ndex\b|\bcontent[eE]ditable\b|"
                       r"createElement\(\s*['\"](?:button|a|input|select|textarea)['\"]")
KEYBOARD_SOURCE = re.compile(r"web/(app|packages/elements)/src/.*(?<!\.test)\.tsx?\Z")
# A test id in a source (`data-testid="x"`, `testId="x"`, `dataset.testid = 'x'`,
# `setAttribute('data-testid', 'x')`), or a template's start before its first `${`: a prefix.
TESTID = re.compile(r"""(?:data-testid|testId|testid)['"\]]?\s*[=:,]\s*\{?\s*[`'"]([^`'"\s$]+)(\$\{)?""")
# An answer a spec writes out: this many of a schema's required members, and this share of them.
FIXTURE = 5
FIXTURE_SHARE = 0.6
KEY = re.compile(r"([A-Za-z_]\w*)\s*[:,}]")  # an object's member (`id: 1`, or `id` alone), at its start
NEIGHBOURS = 2  # the test ids on each side of an added control that a walk past it names
TAB = re.compile(r"""(['"`])(?:Shift\+)?Tab\1""")


# ---- Strings of a line ---------------------------------------------------------------------------

def strings_of(path: str, line: str) -> list[str]:
    """The quoted strings of one line of `path`, in order. A comment line has none. Rust's quotes
    are double only (its `'` is a char or a lifetime); a template literal gives its pieces."""
    return [s for s, _ in _strings(path, line)]


def names(path: str, lines: list[str]) -> list[str]:
    """The quoted names of these lines that are values, not an object's keys (`"name": …`): a key
    is the object's shape, which a list doesn't pin."""
    return [s for line in lines for s, end in _strings(path, line)
            if NAME.match(s) and not line[end:].lstrip().startswith(":")]


def _strings(path: str, line: str) -> list[tuple[str, int]]:
    """Each quoted string of a line, with the index just past its closing quote."""
    text = line.strip()
    if not text or text.startswith(("//", "#", "/*", "*")):
        return []
    rust = path.endswith(".rs")
    out = []
    i, n = 0, len(line)
    while i < n:
        c = line[i]
        if c == "/" and line.startswith("//", i) and not path.endswith((".sh", ".py", ".json")):
            break
        if c == "#" and path.endswith((".sh", ".py")) and (i == 0 or line[i - 1].isspace()):
            break
        if c in "'\"`" and not (rust and c != '"'):
            j, buf, pieces = i + 1, [], []
            while j < n and line[j] != c:
                if line[j] == "\\" and j + 1 < n:
                    buf.append(line[j:j + 2])
                    j += 2
                    continue
                if c == "`" and line.startswith("${", j):
                    pieces.append("".join(buf))
                    buf, depth = [], 0
                    j += 1  # the `$`; then up to the `}` that closes its `{`
                    while j < n:
                        depth += line[j] == "{"
                        depth -= line[j] == "}"
                        j += 1
                        if depth == 0:
                            break
                    continue
                buf.append(line[j])
                j += 1
            if j >= n and c != "`":  # unterminated: an apostrophe in words, not a string
                i += 1
                continue
            out.extend((piece, j + 1) for piece in ([*pieces, "".join(buf)] if c == "`" else ["".join(buf)]))
            i = j + 1
            continue
        i += 1
    return out


# ---- The diff ------------------------------------------------------------------------------------

@dataclass
class Hunk:
    path: str
    lines: list[tuple[str, str]] = field(default_factory=list)  # (" ", "-" or "+", the line)
    start: int = 1  # its first line's number in the new file

    def numbered(self) -> list[tuple[int, str, str]]:
        """Its lines in the new file, each with its number there: (number, " " or "+", the line)."""
        out, n = [], self.start
        for tag, text in self.lines:
            if tag != "-":
                out.append((n, tag, text))
                n += 1
        return out

    @property
    def old(self) -> list[str]:
        return [t for tag, t in self.lines if tag != "+"]

    @property
    def new(self) -> list[str]:
        return [t for tag, t in self.lines if tag != "-"]

    @property
    def removed(self) -> list[str]:
        return [t for tag, t in self.lines if tag == "-"]

    @property
    def added(self) -> list[str]:
        return [t for tag, t in self.lines if tag == "+"]

    def near(self) -> list[str]:
        """The lines it changes, and the context lines around them that are items of the same list
        (a line of quoted strings alone): one name added to a list of one a line has its siblings
        beside it."""
        keep = [tag != " " for tag, _ in self.lines]
        for step in (1, -1):
            run = False
            order = range(len(self.lines)) if step == 1 else range(len(self.lines) - 1, -1, -1)
            for i in order:
                tag, text = self.lines[i]
                if tag != " ":
                    run = True
                elif run and ITEM_LINE.match(text):
                    keep[i] = True
                else:
                    run = False
        return [t for (_, t), k in zip(self.lines, keep) if k]


def hunks_of(diff: str) -> list[Hunk]:
    """The hunks of a unified diff (`git diff -U3`), each with its file's new path."""
    out: list[Hunk] = []
    path, header = "", False  # a file's header runs from `diff --git` to its first `@@`
    for line in diff.splitlines():
        if line.startswith("diff --git "):
            path, header = "", True
        elif header and line.startswith("+++ "):
            path = line[6:] if line.startswith("+++ b/") else ""
        elif line.startswith("@@") and (header or path):
            header = False
            if path:
                m = HUNK_START.match(line)
                out.append(Hunk(path, start=int(m.group(1)) if m else 1))
        elif not header and out and path and out[-1].path == path and line[:1] in (" ", "-", "+"):
            out[-1].lines.append((line[0], line[1:]))
    return out


# ---- The spec files ------------------------------------------------------------------------------

def test_spans(text: str) -> list[tuple[int, int, int]]:
    """(start, end, line) of each `test(…)` and `test.describe(…)` call in a spec's text: a scan that
    skips strings, template literals, comments and regular expressions while it matches brackets."""
    spans = []
    for m in TEST_CALL.finditer(text):
        if in_code(text, m.start()):
            end = close_paren(text, m.end() - 1)
            if end:
                spans.append((m.start(), end, text.count("\n", 0, m.start()) + 1))
    return spans


CODE, STRING, COMMENT = 0, 1, 2


def _code_mask(text: str) -> list[int]:
    """For each character, what it is in: CODE, a STRING (a regex's too) or a COMMENT."""
    mask = [CODE] * len(text)
    i, n = 0, len(text)
    stack: list[int] = []  # brace depths at which a template literal's `${` opened
    depth = 0
    last = ""  # the last code character that isn't a space
    while i < n:
        c = text[i]
        two = text[i:i + 2]
        if two == "//":
            j = text.find("\n", i)
            j = n if j < 0 else j
            mask[i:j] = [COMMENT] * (j - i)
            i = j
            continue
        if two == "/*":
            j = text.find("*/", i + 2)
            j = n if j < 0 else j + 2
            mask[i:j] = [COMMENT] * (j - i)
            i = j
            continue
        if c == "/" and (last == "" or last in "(,=:[!&|?{};+-*%<>~^"):
            j = i + 1
            klass = False
            while j < n and text[j] != "\n":
                if text[j] == "\\":
                    j += 2
                    continue
                if text[j] == "[":
                    klass = True
                elif text[j] == "]":
                    klass = False
                elif text[j] == "/" and not klass:
                    break
                j += 1
            mask[i:j + 1] = [STRING] * (j + 1 - i)
            i, last = j + 1, "/"
            continue
        if c in "'\"" or c == "`" or (c == "}" and stack and stack[-1] == depth):
            if c == "}":
                stack.pop()
                quote = "`"
            else:
                quote = c
            j = i + 1
            while j < n and text[j] != quote:
                if text[j] == "\\":
                    j += 2
                    continue
                if quote == "`" and text.startswith("${", j):
                    break
                if quote != "`" and text[j] == "\n":
                    break
                j += 1
            if quote == "`" and text.startswith("${", j):
                mask[i:j + 2] = [STRING] * (j + 2 - i)
                depth += 1
                stack.append(depth)
                i, last = j + 2, "{"
                continue
            mask[i:j + 1] = [STRING] * (j + 1 - i)
            i, last = j + 1, quote
            continue
        if c == "{":
            depth += 1
        elif c == "}":
            depth -= 1
        if not c.isspace():
            last = c
        i += 1
    return mask


_masks: dict[int, tuple[str, list[int]]] = {}


def _mask(text: str) -> list[int]:
    key = id(text)
    if key not in _masks or _masks[key][0] is not text:
        _masks[key] = (text, _code_mask(text))
    return _masks[key][1]


def in_code(text: str, at: int) -> bool:
    return _mask(text)[at] == CODE


def in_string(text: str, at: int) -> bool:
    return _mask(text)[at] == STRING


def close_paren(text: str, at: int) -> int:
    """The index of the `)` that closes the `(` at `at`, or 0."""
    mask, depth = _mask(text), 0
    for i in range(at, len(text)):
        if mask[i] != CODE:
            continue
        if text[i] in "([{":
            depth += 1
        elif text[i] in ")]}":
            depth -= 1
            if depth == 0:
                return i
    return 0


def place(text: str, at: int) -> int | None:
    """The line of the innermost test (or describe) that holds offset `at`, or None: outside every
    test, so the whole file."""
    inner = None
    for start, end, line in test_spans(text):
        if start <= at <= end and (inner is None or start >= inner[0]):
            inner = (start, line)
    return inner[1] if inner else None


# What a test on Salsa's own H.264 says in its code: the `video` server's state or address, or the
# salsa-dev that decodes it (desktop-helpers.ts).
H264 = re.compile(r"SALSA_E2E_VIDEO_STATE|SALSA_VIDEO_URL|h264DevBin")


def needs_h264(text: str, line: int | None) -> bool:
    """Whether a run of a spec (`text`), or of its test (or describe) at `line` alone, needs the build
    with Salsa's own H.264. Of the others' tests only what is theirs alone is left out: what stands
    outside every test (a helper, a hook, an import), or in a describe around them, counts for all."""
    spans = test_spans(text)
    picked = [(a, b) for a, b, n in spans if n == line]
    for m in H264.finditer(text):
        if not picked or any(a <= m.start() <= b for a, b in picked):
            return True
        inner = max(((a, b) for a, b, _ in spans if a <= m.start() <= b), default=None)
        if inner is None or any(inner[0] < a and b < inner[1] for a, b, _ in spans):
            return True
    return False


# ---- The rules -----------------------------------------------------------------------------------

@dataclass
class Pick:
    spec: str  # path from the repository's top
    line: int | None  # the test's line, or None: the whole file
    why: str


def by_lists(hunks: list[Hunk], specs: dict[str, str]) -> list[Pick]:
    picks = []
    changed = []
    for h in hunks:
        if not list_source(h.path):
            continue
        old, new = names(h.path, h.old), names(h.path, h.new)
        if old != new:
            near = set(names(h.path, h.near()))
            changed.append((h, near, set(old) ^ set(new)))
    if not changed:
        return []
    for spec, text in specs.items():
        for m in LIST.finditer(text):
            if not in_code(text, m.start()):
                continue
            items = {a or b for a, b in ITEM.findall(m.group(1))}
            for h, both, moved in changed:
                shared = items & both
                if len(shared) >= 2 and 2 * len(shared) >= len(items):
                    what = ", ".join(sorted(moved)[:3]) or "their order"
                    picks.append(Pick(spec, place(text, m.start()),
                                      f"lists: {spec}:{line_of(text, m.start())} pins a list {h.path} changes ({what})"))
                    break
    return picks


def by_family(hunks: list[Hunk], specs: dict[str, str]) -> list[Pick]:
    """A spec's list of names that a name the change adds to a product source belongs to: the list
    enumerates a family the change grew (a menu's test ids, pushed one by one over 90 lines, which
    no hunk shows beside the new one)."""
    added, removed = set(), set()
    for h in hunks:
        if NOT_PRODUCT.search(h.path):
            continue
        old = set(names(h.path, h.old))
        added.update(n for n in names(h.path, h.added) if n not in old)
        removed.update(names(h.path, h.removed))
    prefixes = {n: family_prefixes(n) for n in sorted(added - removed)}
    prefixes = {n: ps for n, ps in prefixes.items() if ps}
    if not prefixes:
        return []
    picks = []
    for spec, text in specs.items():
        for m in LIST.finditer(text):
            if not in_code(text, m.start()):
                continue
            items = [a or b for a, b in ITEM.findall(m.group(1))]
            if len(items) < FAMILY:
                continue
            for name, ps in prefixes.items():
                if name in items:
                    continue
                p = next((p for p in ps if family_of(items, p)), None)
                if p:
                    picks.append(Pick(spec, place(text, m.start()),
                                      f"family: {spec}:{line_of(text, m.start())} lists the {p}* names, and the change adds {name}"))
                    break
    return picks


def family_prefixes(name: str) -> list[str]:
    """A name's prefixes that end at a separator, of FAMILY_PREFIX characters or more, longest first."""
    return [name[:i + 1] for i in range(len(name) - 2, FAMILY_PREFIX - 2, -1) if name[i] in SEPARATORS]


def family_of(items: list[str], prefix: str) -> bool:
    k = sum(1 for i in items if i.startswith(prefix))
    return k >= FAMILY and 2 * k >= len(items)


def answers(doc: dict) -> dict[tuple[str, str], tuple[str, str]]:
    """Each operation's (method, path): its operationId, and the form of its answer, as text to
    compare: its status codes, and each success's body as the operation writes it (its media
    types and schema, a shared response resolved, a schema's `$ref` kept as its name, words
    dropped). A member added to a schema many operations answer (`/me` gained one: 48 spec files
    call it) breaks no test but one that pins the body's keys, which `lists` picks through the
    schema's `required`; an error's body is the shared problem, which a spec reads by its status."""
    out = {}
    for path, item in (doc.get("paths") or {}).items():
        for method in METHODS:
            op = (item or {}).get(method)
            if not isinstance(op, dict):
                continue
            sig = {}
            for status, resp in (op.get("responses") or {}).items():
                resp = resolve(doc, resp, ())
                body = None
                if str(status).startswith("2") and isinstance(resp, dict):
                    body = {mt: (c or {}).get("schema") for mt, c in (resp.get("content") or {}).items()}
                sig[str(status)] = body
            out[(method, path)] = (op.get("operationId") or "", json.dumps(sig, sort_keys=True))
    return out


WORDS = ("description", "summary", "title", "example", "examples", "externalDocs")


def resolve(doc: dict, node, seen: tuple[str, ...], names: bool = False):
    """`node` with each local `$ref` but a schema's replaced by what it names (once on a path: a
    cycle stays a `$ref`), and the words that describe it dropped. `names`: its keys are properties' names
    (a `title` member), not words."""
    if isinstance(node, list):
        return [resolve(doc, n, seen) for n in node]
    if not isinstance(node, dict):
        return node
    if names:
        return {k: resolve(doc, v, seen) for k, v in node.items()}
    ref = node.get("$ref")
    if isinstance(ref, str) and ref.startswith("#/components/schemas/"):
        return {"$ref": ref}  # its name: what the schema holds is a member's change, not the answer's form
    if isinstance(ref, str) and ref.startswith("#/"):
        if ref in seen:
            return {"$ref": ref}
        target = doc
        for part in ref[2:].split("/"):
            target = target.get(part.replace("~1", "/").replace("~0", "~"), {}) if isinstance(target, dict) else {}
        return resolve(doc, target, (*seen, ref))
    return {k: resolve(doc, v, seen, k in ("properties", "patternProperties")) for k, v in node.items() if k not in WORDS}


def altered(old_text: str | None, new_text: str | None) -> list[tuple[str, str, str]]:
    """The operations (method, path, operationId) whose answer the change alters: their success
    statuses or a success's body's form, a status they answer no more, or they are gone. A new one no spec but the change's own calls."""
    try:
        old = answers(json.loads(old_text)) if old_text else {}
        new = answers(json.loads(new_text)) if new_text else {}
    except ValueError:
        return []

    def changed(was: str, now: str | None) -> bool:
        if now is None:
            return True
        a, b = json.loads(was), json.loads(now)
        ok = lambda sig: {k: v for k, v in sig.items() if k.startswith("2")}  # noqa: E731
        return ok(a) != ok(b) or bool(set(a) - set(b))  # an error added (a 503 for a node away) breaks no test
    return sorted((m, p, op) for (m, p), (op, sig) in old.items() if changed(sig, new.get((m, p), (None, None))[1]))


def path_pattern(path: str) -> re.Pattern:
    """A spec's string that names an operation's path: whole (`/api/v1/admin/users/${id}`, or from
    the API's root, `'/admin/users/x'`), or up to its last parameter (a `startsWith` of
    `${url}/api/v1/admin/users/`)."""
    param = r"(?:\$\{[^}]*\}|[^/'\"`\s?#$]+)"
    parts = re.split(r"(\{[^}]*\})", path)
    body = "".join(param if p.startswith("{") else re.escape(p) for p in parts)
    alts = [body + r"(?=['\"`?#])"]
    if len(parts) >= 3 and parts[-1] == "" and parts[-3].endswith("/"):
        alts.append("".join(param if p.startswith("{") else re.escape(p) for p in parts[:-2]) + r"(?=['\"`])")
    return re.compile(r"(?:(?<=['\"`}])(?:/api/v1)?|/api/v1)(?:" + "|".join(alts) + ")")


def window(text: str, at: int) -> str:
    """The OP_WINDOW lines on each side of offset `at`, within the innermost test that holds it."""
    lo, hi = 0, len(text)
    for start, end, _ in test_spans(text):
        if start <= at <= end and start >= lo:
            lo, hi = start, end
    a = at
    for _ in range(OP_WINDOW + 1):
        a = text.rfind("\n", lo, a)
        if a < 0:
            a = lo
            break
    b = at
    for _ in range(OP_WINDOW + 1):
        b = text.find("\n", b + 1, hi)
        if b < 0:
            b = hi
            break
    return text[max(a, lo):min(b, hi) + 1]


def method_words(method: str) -> re.Pattern:
    return re.compile(rf"""['"`]{method.upper()}['"`]|\.{method}\s*\(""")


def by_operations(openapi: tuple[str | None, str | None] | None, specs: dict[str, str]) -> list[Pick]:
    """The tests of specs that call an operation whose answer the change alters (a status or a
    body's schema in api/openapi.json): by its path in a string, with its method named near it
    (GET, the default, when no other is), or by the client's method (`adminUserDelete(`)."""
    ops = altered(*openapi) if openapi else []
    picks: list[Pick] = []
    words = {m: method_words(m) for m in METHODS}
    for method, path, op in ops:
        pat = path_pattern(path)
        parts = op.split("_")
        client = re.compile(rf"(?<![\w$]){re.escape(parts[0] + ''.join(p[:1].upper() + p[1:] for p in parts[1:]))}\s*\(|"
                            rf"\b{re.escape(op)}\b") if op else None
        for spec, text in specs.items():
            found = []
            for m in pat.finditer(text):
                if not in_string(text, m.start()):
                    continue
                near = window(text, m.start())
                if words[method].search(near) or (method == "get" and not any(w.search(near) for w in words.values())):
                    found.append(m.start())
            if client:
                found += [m.start() for m in client.finditer(text) if not _mask(text)[m.start()] == COMMENT]
            tests = set()
            for at in sorted(found):
                where = place(text, at)
                if where in tests:
                    continue
                tests.add(where)
                picks.append(Pick(spec, where, f"operations: {spec}:{line_of(text, at)} calls {method.upper()} {path} "
                                               f"({op}), whose answer the change alters"))
    return picks


def required(text: str | None) -> dict[str, set[str]]:
    """Each schema's required members."""
    try:
        doc = json.loads(text) if text else {}
    except ValueError:
        return {}
    schemas = (doc.get("components") or {}).get("schemas") or {}
    return {name: set(s.get("required") or ()) for name, s in schemas.items() if isinstance(s, dict)}


def objects(text: str) -> list[tuple[int, set[str]]]:
    """Each `{…}` a spec's code writes without a spread: where it opens, and its own members."""
    mask, out = _mask(text), []
    stack: list[list] = []  # [bracket, where, members, a member may begin here, it has a spread]
    for i, c in enumerate(text):
        if mask[i] != CODE:
            continue
        if c in "([{":
            stack.append([c, i, set(), True, False])
            continue
        if not stack:
            continue
        top = stack[-1]
        if c in ")]}":
            stack.pop()
            if top[0] == "{" and top[2] and not top[4]:
                out.append((top[1], top[2]))
        elif c == ",":
            top[3] = True
        elif top[0] == "{" and top[3] and not c.isspace():
            top[3] = False
            top[4] = top[4] or text.startswith("...", i)
            if m := KEY.match(text, i):
                top[2].add(m.group(1))
    return out


def by_fixtures(openapi: tuple[str | None, str | None] | None, specs: dict[str, str]) -> list[Pick]:
    """The tests whose own objects lack a member that a schema they stand for came to require."""
    was, now = (required(t) for t in openapi or (None, None))
    grown = {name: (was[name], members - was[name]) for name, members in now.items()
             if name in was and members - was[name] and len(was[name]) >= FIXTURE}
    picks = []
    for spec, text in specs.items() if grown else ():
        for at, members in objects(text):
            for name, (had, new) in grown.items():
                have = had & members
                if len(have) >= FIXTURE and len(have) >= FIXTURE_SHARE * len(had) and new - members:
                    picks.append(Pick(spec, place(text, at), f"fixtures: {spec}:{line_of(text, at)} writes a {name} "
                                                             f"without {', '.join(sorted(new - members))}"))
    return picks


def list_source(path: str) -> bool:
    """Whether a list `path` changes can be one a spec pins: any file's but a spec's own (which
    changes with its own tests) or a doc's."""
    return not path.endswith((".spec.ts", ".md"))


def by_gone(hunks: list[Hunk], specs: dict[str, str], still_there) -> list[Pick]:
    removed, added = set(), set()
    for h in hunks:
        if NOT_PRODUCT.search(h.path):
            continue
        for line in h.removed:
            removed.update(s for s in strings_of(h.path, line) if len(s.strip()) >= GONE_MIN and re.search(r"[A-Za-z]", s))
        for line in h.added:
            added.update(strings_of(h.path, line))
    candidates = sorted(s for s in removed - added if not any(s in a for a in added))
    picks: list[Pick] = []
    checked: dict[str, bool] = {}
    for spec, text in specs.items():
        for s in candidates:
            at = text.find(s)
            while at >= 0 and not in_string(text, at):  # in a string: not code, not a comment
                at = text.find(s, at + 1)
            if at < 0:
                continue
            if s not in checked:
                checked[s] = still_there(s)
            if checked[s]:
                continue
            picks.append(Pick(spec, place(text, at), f"gone: {spec}:{line_of(text, at)} expects {s!r}, which the change removes"))
    return picks


def line_of(text: str, at: int) -> int:
    return text.count("\n", 0, at) + 1


def by_modules(hunks: list[Hunk], specs: dict[str, str]) -> list[Pick]:
    picks = []
    stems = sorted({stem_of(h.path) for h in hunks if MODULE.match(h.path)} - {""})
    for stem in stems:
        word = re.compile(rf"(?<![\w.$])(?:{'|'.join(map(re.escape, spellings(stem)))})\s*\(")  # called
        found = {spec: [m.start() for m in word.finditer(text) if in_code(text, m.start())] for spec, text in specs.items()}
        found = {spec: at for spec, at in found.items() if at}
        if not found or len(found) > MODULE_FILES:
            continue
        for spec, at in found.items():
            text = specs[spec]
            for a in at:
                picks.append(Pick(spec, place(text, a), f"modules: {spec}:{line_of(text, a)} reads `{stem}`, which the change edits"))
    return picks


def stem_of(path: str) -> str:
    name = path.rsplit("/", 1)[-1].split(".", 1)[0]
    return "" if len(name) < 5 or name in ("index", "types", "utils") else name


def spellings(stem: str) -> list[str]:
    """A module's name as code spells it: `cast-engine` is castEngine, CastEngine or cast_engine."""
    parts = re.split(r"[-_]", stem)
    camel = parts[0] + "".join(p[:1].upper() + p[1:] for p in parts[1:])
    return sorted({stem.replace("-", "_"), camel, camel[:1].upper() + camel[1:]})


def by_pictures(paths: list[str], specs: dict[str, str]) -> list[Pick]:
    drawn = [p for p in paths if PICTURE.match(p)]
    if not drawn:
        return []
    more = f" and {len(drawn) - 1} more" if len(drawn) > 1 else ""
    picks: list[Pick] = []
    for spec, text in specs.items():
        tests = set()  # each test once: the guides' walk takes dozens of pictures
        for m in SHOT.finditer(text):
            at = place(text, m.start())
            if in_code(text, m.start()) and at not in tests:
                tests.add(at)
                what = "compares a screenshot with its baseline" if m.group(1) else "takes a guide's picture"
                picks.append(Pick(spec, at, f"pictures: {spec}:{line_of(text, m.start())} {what} of "
                                            f"what {drawn[0]}{more} draws"))
    return picks


def by_keyboard(hunks: list[Hunk], specs: dict[str, str], source) -> list[Pick]:
    """The tests that walk past a focusable control the change adds (or moves) with Tab: a test
    that presses Tab or Shift+Tab and names, in a string, one of the NEIGHBOURS test ids nearest
    the control on each side in its file (the controls a Tab walk passes on its way). Ask, put
    between Agent and Full screen, broke three walks from Full screen to Agent."""
    anchors: dict[str, tuple[str, int, bool]] = {}  # a test id: the control it is beside, and whether a prefix
    paths = sorted({h.path for h in hunks if KEYBOARD_SOURCE.match(h.path)})
    for path in paths:
        controls, added = [], set()
        for h in (h for h in hunks if h.path == path):
            removed = {t.strip() for t in h.removed}
            for n, tag, text in h.numbered():
                if tag != "+":
                    continue
                added.add(n)
                code = text.strip()
                if code.startswith(("//", "*", "/*", "{/*")) or code in removed:  # words, or the same line re-indented
                    continue
                if FOCUSABLE.search(text):
                    controls.append(n)
        if not controls:
            continue
        text = source(path)
        if text is None:
            continue
        ids = [(n, m.group(1), bool(m.group(2))) for n, line in enumerate(text.splitlines(), 1) if n not in added
               for m in TESTID.finditer(line) if len(m.group(1)) >= 5 and "-" in m.group(1)]
        for c in controls:
            for n, tid, prefix in [*[i for i in ids if i[0] < c][-NEIGHBOURS:], *[i for i in ids if i[0] > c][:NEIGHBOURS]]:
                anchors.setdefault(tid, (path, c, prefix))
    if not anchors:
        return []
    names = re.compile("|".join(rf"""[`'"]{re.escape(t)}{'' if prefix else "[`'\"]"}""" for t, (_, _, prefix) in anchors.items()))
    picks: list[Pick] = []
    for spec, text in specs.items():
        for line, at, tid in walks(text, names):
            path, c, _ = anchors[tid] if tid in anchors else next(v for k, v in anchors.items() if tid.startswith(k))
            picks.append(Pick(spec, line, f"keyboard: {spec}:{line_of(text, at)} walks with Tab past {tid}, "
                                          f"beside the control {path}:{c} adds"))
    return picks


def walks(text: str, names: re.Pattern) -> list[tuple[int | None, int, str]]:
    """The tests of a spec that press Tab or Shift+Tab and name one of `names` in a string: (the
    test's line, None for the whole file; where it presses; the name), each test once. A press in a
    helper outside every test (`pressTo(page, 'Tab', id)`) is the walk of each test that calls it,
    which names one in its own code or the helper's; a press outside every test and helper, the
    whole file's when it names one. A `'Tab'` that is a list's item is data (xdotool's
    `['key', 'Tab']`, typed into a desktop), not a key the page is walked with."""
    def named(lo: int, hi: int) -> str | None:
        hit = next((n for n in names.finditer(text, lo, hi) if in_string(text, n.start())), None)
        return hit.group(0)[1:].rstrip("`'\"") if hit else None

    presses = [m.start() for m in TAB.finditer(text) if in_string(text, m.start()) and opener(text, m.start()) != "["]
    out: list[tuple[int | None, int, str]] = []
    seen: set[int | None] = set()
    for at in presses:
        tests: list[tuple[tuple[int, int, int], tuple[int, int]]] = []  # a test, and the helper's text it reaches
        if sp := span_at(text, at):
            tests.append((sp, (at, at)))
        elif h := helper_at(text, at):
            name, lo, hi = h
            call = re.compile(rf"(?<![\w$.]){re.escape(name)}\s*\(")
            for m in call.finditer(text):
                sp = span_at(text, m.start()) if in_code(text, m.start()) else None
                if sp:
                    tests.append((sp, (lo, hi)))
        else:
            tid = None if None in seen else named(0, len(text))
            if tid:
                seen.add(None)
                out.append((None, at, tid))
            continue
        for (start, end, line), (lo, hi) in tests:
            tid = None if line in seen else (named(start, end) or named(lo, hi))
            if tid:
                seen.add(line)
                out.append((line, at, tid))
    return out


HELPER = re.compile(r"(?:\bfunction\s+([\w$]+)\s*\(|\b(?:const|let)\s+([\w$]+)\s*=\s*(?:async\s*)?(?:\([^)]*\)|[\w$]+)\s*(?::[^=]*)?=>)")


def helper_at(text: str, at: int) -> tuple[str, int, int] | None:
    """The function outside every test whose text holds offset `at`: its name, and its text's span
    (to the next function or test), or None."""
    spans = test_spans(text)
    defs = [m for m in HELPER.finditer(text, 0, at) if in_code(text, m.start())
            and not any(s <= m.start() <= e for s, e, _ in spans)]
    if not defs:
        return None
    d = defs[-1]
    nxt = [m.start() for m in HELPER.finditer(text, at) if in_code(text, m.start())] + [s for s, _, _ in spans if s > at]
    return d.group(1) or d.group(2), d.start(), min(nxt, default=len(text))


def opener(text: str, at: int) -> str:
    """The bracket that holds offset `at` (`(`, `[` or `{`), or "" at the top."""
    mask, depth = _mask(text), 0
    for i in range(at - 1, -1, -1):
        if mask[i] != CODE:
            continue
        if text[i] in ")]}":
            depth += 1
        elif text[i] in "([{":
            if depth == 0:
                return text[i]
            depth -= 1
    return ""


def span_at(text: str, at: int) -> tuple[int, int, int] | None:
    """The innermost test (or describe) that holds offset `at`: (start, end, line), or None."""
    inner = None
    for span in test_spans(text):
        if span[0] <= at <= span[1] and (inner is None or span[0] >= inner[0]):
            inner = span
    return inner


def select(diff: str, specs: dict[str, str], still_there, paths: list[str] | None = None,
           openapi: tuple[str | None, str | None] | None = None, source=None) -> list[Pick]:
    """The tests that pin what a change changes: `diff` is its text, `paths` its files (a hunk
    isn't there for every one: a binary, a deletion's mode), `openapi` the API's text before and
    after it, when it changes it, `source` a changed file's text after it (None: where it isn't;
    by default the hunks' own lines, as far as they go)."""
    _masks.clear()  # these specs' alone: a backtest's earlier revisions' held hundreds of MB
    hunks = hunks_of(diff)
    paths = paths if paths is not None else sorted({h.path for h in hunks})
    return (by_lists(hunks, specs) + by_family(hunks, specs) + by_gone(hunks, specs, still_there)
            + by_modules(hunks, specs) + by_pictures(paths, specs) + by_operations(openapi, specs)
            + by_fixtures(openapi, specs)
            + by_keyboard(hunks, specs, source or hunk_text(hunks)))


def hunk_text(hunks: list[Hunk]):
    """A file's text as far as its hunks show it: their new lines at their numbers, blank between."""
    def text(path: str) -> str | None:
        lines: dict[int, str] = {n: t for h in hunks if h.path == path for n, _, t in h.numbered()}
        return "\n".join(lines.get(n, "") for n in range(1, max(lines, default=0) + 1)) if lines else None
    return text


def targets(picks: list[Pick]) -> list[str]:
    """Playwright's arguments, from web/: a spec file, or FILE:LINE for one test, each once."""
    whole = {p.spec for p in picks if p.line is None}
    out = []
    for p in picks:
        arg = p.spec[len("web/"):] + ("" if p.spec in whole else f":{p.line}")
        if arg not in out:
            out.append(arg)
    return out


# ---- What failed ---------------------------------------------------------------------------------

SUMMARY = re.compile(r"^\s+(\d+) (failed|flaky|interrupted|skipped|passed|did not run)\b")
OUTSIDE = re.compile(r"^\s+(\d+) errors? (?:was|were) not a part of any test")
LISTED = re.compile(r"^\s+\[[\w-]+\] › (tests/e2e/\S+?\.spec\.ts):\d+:\d+ › ")


def failed(log: str) -> list[str]:
    """The spec files whose tests failed in a Playwright run, by its list reporter's summary at the
    log's end (`  3 failed` and a line for each test), in the order they are listed. Empty when the
    log can't say all of them: no summary, an error outside the tests, tests that didn't run, a
    count its lines don't match, or nothing failed."""
    lines = log.splitlines()
    start = max((i for i, line in enumerate(lines) if SUMMARY.match(line)), default=-1)
    if start < 0:
        return []
    while start > 0 and (SUMMARY.match(lines[start - 1]) or LISTED.match(lines[start - 1])
                         or OUTSIDE.match(lines[start - 1])):
        start -= 1  # the summary's first line
    counts: dict[str, int] = {}
    listed: dict[str, list[str]] = {}
    head = ""
    for line in lines[start:]:
        if m := SUMMARY.match(line):
            head = m.group(2)
            counts[head] = counts.get(head, 0) + int(m.group(1))
        elif OUTSIDE.match(line):
            return []
        elif (m := LISTED.match(line)) and head:
            listed.setdefault(head, []).append(m.group(1))
    bad = [k for k in ("failed", "flaky") if counts.get(k)]
    if not bad or counts.get("did not run") or counts.get("interrupted"):
        return []
    if any(len(listed.get(k, [])) != counts[k] for k in bad):
        return []
    out: list[str] = []
    for f in (f for k in bad for f in listed[k]):
        if f not in out:
            out.append(f)
    return out


def cmd_failed(a) -> int:
    files = failed(Path(a.log).read_text(errors="replace")) if Path(a.log).is_file() else []
    for f in files:
        print(f)
    return 0 if files else 1


# ---- Git -----------------------------------------------------------------------------------------

def git(root: Path, *args: str) -> str:
    return subprocess.run(["git", *args], cwd=root, check=True, capture_output=True, text=True).stdout


def spec_texts(root: Path, rev: str | None, skip: set[str]) -> dict[str, str]:
    """The spec files at `rev` (None: the working tree), less those in `skip`."""
    if rev is None:
        paths = git(root, "ls-files", "--", SPEC_DIR).split()
    else:
        paths = git(root, "ls-tree", "-r", "--name-only", rev, "--", SPEC_DIR).split()
    out = {}
    for p in paths:
        if not p.endswith(".spec.ts") or p in skip:
            continue
        if rev is None:
            f = root / p
            if f.is_file():
                out[p] = f.read_text(errors="replace")
        else:
            out[p] = git(root, "show", f"{rev}:{p}")
    return out


def still_in(root: Path, rev: str | None):
    """Whether a string is still in a product source at `rev` (None: the working tree)."""
    def check(s: str) -> bool:
        found = subprocess.run(["git", "grep", "-l", "-F", "-e", s, *([rev] if rev else []), "--", *PRODUCT_PATHS],
                               cwd=root, capture_output=True, text=True).stdout.split()
        return any(not NOT_PRODUCT.search(p.split(":", 1)[1] if rev else p) for p in found)
    return check


def merging(root: Path, base: str, rev: str | None, changed: list[str] | None = None) -> tuple[set[str], list[Pick]]:
    """The spec files a change from `base` to `rev` (None: the working tree, of the paths `changed`)
    edits, and the tests of the others that pin what it changes."""
    if changed is None:
        changed = git(root, "diff", "--name-only", "--no-renames", base, rev).split()
    edited = {p for p in changed if p.startswith(SPEC_DIR)}
    if not changed:
        return edited, []
    diff = git(root, "diff", "-U3", "--no-color", "--no-ext-diff", "--no-renames", base, *([rev] if rev else []), "--", *changed)
    openapi = (text_at(root, base, OPENAPI), text_at(root, rev, OPENAPI)) if OPENAPI in changed else None
    return edited, select(diff, spec_texts(root, rev, edited), still_in(root, rev), changed, openapi,
                          lambda path: text_at(root, rev, path))


def text_at(root: Path, rev: str | None, path: str) -> str | None:
    """A file's text at `rev` (None: the working tree), or None where it isn't."""
    if rev is None:
        f = root / path
        return f.read_text(errors="replace") if f.is_file() else None
    r = subprocess.run(["git", "show", f"{rev}:{path}"], cwd=root, capture_output=True, text=True)
    return r.stdout if r.returncode == 0 else None


def cmd_select(a) -> int:
    root = Path(a.root).resolve()
    changed = [p for p in Path(a.changed).read_text().split("\n") if p]
    _, picks = merging(root, a.base, None, changed)
    for p in picks:
        print(f"# {p.why}")
    for t in targets(picks):
        print(t)
    return 0


def cmd_backtest(a) -> int:
    """The rules over main's last N merges (its first-parent commits, those whose subject matches
    `--grep` when given; or the commits named), as each merge's change against main before it:
    what each would have added to its `e2e.changed`."""
    root = Path(a.root).resolve()
    durations = load_durations(Path(a.durations)) if a.durations else {}
    revs = a.commits or git(root, "log", "--first-parent", f"-{a.n}", "--format=%H",
                            *([f"--grep={a.grep}"] if a.grep else []), a.main).split()
    rows = []
    for rev in revs:
        parents = git(root, "rev-list", "--parents", "-n1", rev).split()[1:]
        if not parents:  # the history's first commit: a change against nothing
            continue
        base = parents[0]
        edited, picks = merging(root, base, rev)
        ts = targets(picks)
        secs = sum(seconds(t, durations) for t in ts)
        subject = git(root, "log", "-1", "--format=%s", rev).strip()
        rules: dict[str, set[str]] = {}
        for p in picks:
            rules.setdefault(rule_of(p), set()).add(p.spec)
        adds = {k: round(secs - sum(seconds(t, durations) for t in targets([p for p in picks if rule_of(p) != k])), 1)
                for k in sorted(rules)}  # the seconds of what no other rule picks
        rows.append({"rev": rev[:8], "subject": subject[:70], "edited": len(edited), "targets": ts,
                     "files": len({t.split(":")[0] for t in ts}), "seconds": round(secs, 1),
                     "rules": {k: len(v) for k, v in sorted(rules.items())}, "adds": adds, "why": [p.why for p in picks]})
    if a.json:
        json.dump(rows, sys.stdout, indent=1)
        print()
        return 0
    for r in rows:
        print(f"{r['rev']} {r['files']:2d} file(s) {len(r['targets']):2d} target(s) {r['seconds']:6.1f} s  {r['subject']}")
        for w in r["why"] if a.verbose else []:
            print(f"    {w}")
    if rows:
        files = sorted(r["files"] for r in rows)
        secs = sorted(r["seconds"] for r in rows)
        print(f"{len(rows)} merge(s): spec files added median {files[len(files) // 2]}, mean "
              f"{sum(files) / len(files):.1f}, max {files[-1]}; test seconds added median {secs[len(secs) // 2]}, "
              f"mean {sum(secs) / len(secs):.1f}, max {secs[-1]}; {sum(1 for r in rows if r['targets'])} added any")
        for rule in sorted({k for r in rows for k in r["rules"]}):
            got = [r["rules"][rule] for r in rows if rule in r["rules"]]
            adds = sorted(r["adds"].get(rule, 0.0) for r in rows)
            print(f"  {rule}: {len(got)} merge(s) gained any, spec files {sum(got)} in all, at most {max(got)}; "
                  f"test seconds it alone adds median {adds[len(adds) // 2]}, mean {sum(adds) / len(adds):.1f}, max {adds[-1]}")
    return 0


def rule_of(p: Pick) -> str:
    return p.why.split(":", 1)[0]


def load_durations(log: Path) -> dict[tuple[str, int], float]:
    """Each test's seconds, by its file and line, from a Playwright list reporter's log (the
    e2e.log of a whole run): the median of its tries."""
    found: dict[tuple[str, int], list[float]] = {}
    pat = re.compile(r"[✓✘-]\s+\d+ \[\w+\] › (tests/e2e/[\w.-]+):(\d+):\d+ › .*\((\d+(?:\.\d+)?)(m?s)\)\s*$")
    for line in log.read_text(errors="replace").splitlines():
        m = pat.search(line)
        if m:
            v = float(m.group(3)) / (1000 if m.group(4) == "ms" else 1)
            found.setdefault((m.group(1), int(m.group(2))), []).append(v)
    return {k: sorted(v)[len(v) // 2] for k, v in found.items()}


def seconds(target: str, durations: dict[tuple[str, int], float]) -> float:
    """A target's seconds by the durations: a test's own (by its line, near enough: the log is of
    another commit), or a file's tests' sum. Unknown: 10 s."""
    file, _, line = target.partition(":")
    mine = {k: v for k, v in durations.items() if k[0] == file}
    if not mine:
        return 10.0
    if not line:
        return sum(mine.values())
    near = min(mine, key=lambda k: abs(k[1] - int(line)))
    return mine[near]


def cmd_h264(a) -> int:
    for spec in a.specs:
        path, _, line = spec.partition(":")
        if needs_h264((Path(a.root) / path).read_text(), int(line) if line else None):
            print(spec)
    return 0


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(description=(__doc__ or "").split("\n\n")[0])
    sub = p.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("select", help="the tests a change pins: Playwright's arguments, one a line")
    s.add_argument("--root", default=".")
    s.add_argument("--base", required=True, help="the commit the change is against")
    s.add_argument("--changed", required=True, help="a file of the change's paths, one a line ($GATE_CHANGED)")
    s.set_defaults(fn=cmd_select)
    f = sub.add_parser("failed", help="the spec files whose tests failed in a Playwright run's log, one a line")
    f.add_argument("log")
    f.set_defaults(fn=cmd_failed)
    h = sub.add_parser("h264", help="those of the specs (FILE or FILE:LINE) that need the build with Salsa's own H.264")
    h.add_argument("--root", default=".")
    h.add_argument("specs", nargs="+")
    h.set_defaults(fn=cmd_h264)
    b = sub.add_parser("backtest", help="the rules over main's merges")
    b.add_argument("--root", default=".")
    b.add_argument("--main", default="origin/main")
    b.add_argument("-n", type=int, default=50)
    b.add_argument("--grep", help="only the commits whose subject matches this (git log's --grep)")
    b.add_argument("--durations", help="an e2e.log of a run of every check, for each test's seconds")
    b.add_argument("--json", action="store_true")
    b.add_argument("-v", "--verbose", action="store_true")
    b.add_argument("commits", nargs="*")
    b.set_defaults(fn=cmd_backtest)
    a = p.parse_args(argv)
    return a.fn(a)


if __name__ == "__main__":
    sys.exit(main())
