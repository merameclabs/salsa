#!/usr/bin/env python3
"""The deep gate lines a change can break without editing them: the lines whose scripts pin what it alters.

A deep line (`[deep]` in gates.toml) runs only in a run of every check. One
that pins a JSON object's keys exactly, or a value, fails there after a change alters that on
purpose (34.pt.acks pinned the WSS link as `{"transport", "send_window"}` when it gained `rate`;
12.tickets.handoff the ticket's claims when it gained `login`; 45.rungs.native `layers == 2` when
the watch rung went to three). discover.py makes the lines this names checks of the change, as it
does a deep line the change adds ("A deep line's first run is its change's"), by these rules
over the change's diff and the deep lines' scripts, with no build:

- **shape:** a field or a key that a hunk of a product source adds or removes (`pub name: T` in
  Rust, `"name":` in a `json!`, a web/ source or api/openapi.json; not tests, checks or docs:
  NOT_PRODUCT), and a deep script's literal comparison of keys (`== {"a": …, "b": …}`, `keys ==
  ["a", "b"]`) that holds two or more of its struct's or object's names, at least half of its
  own, one of them a name of three or more characters pinned in at most RARE deep scripts (`kind`,
  `name`, `id` are in many: they say nothing). Or `(keys_unsorted | last) == "a"`, and the change
  adds a key after `a`, at its object's end. A field removed and added in the same file is a move,
  and counts for nothing.
- **value:** a line that the change rewrites with one number in it changed and nothing else (`layers:
  2` to `layers: 3`, a test's pin moved with the code: tests count here, being where a change
  re-pins what it alters), and a deep script's `.name == N` (or `["name"] == N`) with a name of
  that line and its old number, of a name in at most RARE deep scripts' value comparisons.

A script that several lines run with a mode each (`checks/app/runs.sh budget`) is read as each
line runs it: the branches of its `case` for the other modes left out. What a text rule can't see
stays with the change's author and reviewer: a rule a check holds in words (that a revoke ends
the sessions it authorized, a pacing, which frames a watcher drops).

**The cap.** A deep line takes 10 to 120 s, and the rules are crude, so a change runs at most CAP
of them: those picked by the rarest name first (the fewest deep scripts naming it), then by name.
discover.py's `why` for the lines it picks names those it left, and `deep_pins.py select` prints
both. Over 150 merges to 2026-12-13 (`deep_pins.py backtest -n 150`, a minute) 124 picked no
deep line, 26 one to three, one left a fourth over the cap: 45 line runs, about 930 s of check
time by each line's median, 6 s a merge. They pick the four failures of that time that a
text can see: 34.pt.acks, 12.tickets.handoff, 45.rungs.native, and 46.human.request (`suspended`
added after `request`, which the gate pins as the session's last key). test_deep_pins.py holds
them, each change recorded in testdata/pins/deep/.
"""

from __future__ import annotations

import argparse
import bisect
import json
import re
import subprocess
import sys
from dataclasses import dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CAP = 3  # deep lines one change runs at most
RARE = 3  # a name counts when it is pinned in at most this many deep scripts
# Product sources, whose fields a check may pin: not tests, checks or docs (e2e_pins.py's NOT_PRODUCT,
# with Rust's `*_tests.rs` beside the module they test).
NOT_PRODUCT = re.compile(r"(^|/)(tests?|checks|testdata|fuzz|benches|examples)/|^(docs|tools|sdk|vendor)/|"
                         r"\.md$|(^|[/_])tests?\.rs$|\.test\.ts$|^web/(scripts|tests)/")
SHAPE_SOURCE = re.compile(r"crates/.*\.rs\Z|web/(app|packages/[\w-]+)/src/.*\.tsx?\Z|api/openapi\.json\Z")
VALUE_SOURCE = re.compile(r"(crates|web)/.*\.(rs|tsx?)\Z|api/openapi\.json\Z")
SCRIPT_HELPER = re.compile(r"""[/"']([\w.-]+\.(?:sh|py|jq|mjs|js))\b""")

# A Rust field (`pub name: T`) and a quoted key (`"name":`, not a path's `::`).
FIELD = re.compile(r"\bpub(?:\([\w ]*\))?\s+(?:r#)?([a-z_][a-z0-9_]*)\s*:(?!:)")
KEY = re.compile(r'"([A-Za-z_][\w-]*)"\s*:(?!:)')
# A deep script's comparisons. The quotes may be escaped (a jq program in a double-quoted shell string).
Q = r'\\?"'
OBJ_PIN = re.compile(r"==\s*\{")
LIST_PIN = re.compile(r"==\s*\[")
LAST_PIN = re.compile(r"\bkeys(?:_unsorted)?\b[^=\n]{0,40}==\s*" + Q + r"([A-Za-z_][\w-]*)" + Q)
PIN_KEY = re.compile(Q + r"([A-Za-z_][\w-]*)" + Q + r"\s*:|[{,]\s*([A-Za-z_]\w*)\s*:")
PIN_ITEM = re.compile(Q + r"([A-Za-z_][\w-]*)" + Q)
VALUE_PIN = re.compile(r"(?:\.|\[" + Q + r")([A-Za-z_]\w*)(?:" + Q + r"\])?\s*==\s*(-?\d+(?:\.\d+)?)(?![\w.])")
NUMBER = re.compile(r"(?<![\w.])-?\d+(?:\.\d+)?(?![\w.])")
WORD = re.compile(r"[A-Za-z_]\w{2,}")


# ---- The diff ------------------------------------------------------------------------------------

@dataclass
class Hunk:
    path: str
    old_start: int
    new_start: int
    lines: list[tuple[str, str, int]] = field(default_factory=list)  # (" ", "-" or "+", the line, its number)

    @property
    def removed(self) -> list[tuple[str, int]]:
        return [(t, n) for tag, t, n in self.lines if tag == "-"]

    @property
    def added(self) -> list[tuple[str, int]]:
        return [(t, n) for tag, t, n in self.lines if tag == "+"]


HEADER = re.compile(r"^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@")


def hunks_of(diff: str) -> list[Hunk]:
    """The hunks of a unified diff, each line with its number in the old file (`-`, ` `) or the new (`+`)."""
    out: list[Hunk] = []
    path, header, old, new = "", False, 0, 0
    for line in diff.splitlines():
        if line.startswith("diff --git "):
            path, header = "", True
        elif header and line.startswith("+++ "):
            path = line[6:] if line.startswith("+++ b/") else ""
        elif (m := HEADER.match(line)) and (header or path):
            header = False
            old, new = int(m.group(1)), int(m.group(2))
            if path:
                out.append(Hunk(path, old, new))
        elif not header and out and path and out[-1].path == path and line[:1] in (" ", "-", "+"):
            tag = line[0]
            out[-1].lines.append((tag, line[1:], new if tag == "+" else old))
            old += tag != "+"
            new += tag != "-"
    return out


# ---- A source's objects --------------------------------------------------------------------------

@dataclass
class Shape:
    """A source's fields and keys: each one's offset, name and the offset of the `{` it is in."""
    text: str
    names: list[tuple[int, str, int]]
    starts: list[int]  # each line's offset

    def at_line(self, number: int) -> list[tuple[str, int]]:
        """The names on line `number` (from 1), with the block each is in."""
        if not 0 < number <= len(self.starts):
            return []
        lo, hi = self.starts[number - 1], self.starts[number] if number < len(self.starts) else len(self.text)
        return [(name, block) for at, name, block in self.names if lo <= at < hi]

    def siblings(self, block: int) -> set[str]:
        return {name for _, name, b in self.names if b == block}

    def before_last(self, name: str, block: int) -> str | None:
        """The key before `name` when `name` is its block's last: what was last before it was added."""
        mine = [n for _, n, b in self.names if b == block]
        return mine[-2] if len(mine) > 1 and mine[-1] == name else None


def shape_of(path: str, text: str) -> Shape:
    """The fields and keys of a source in code (not in a comment or inside a string), each with the
    block (`{`) it is directly in, by a scan that skips strings and comments while it matches braces."""
    code, opens = _scan(path, text)  # code: offsets of string starts and code; opens: (offset, the block it opened in) events
    events = [at for at, _ in opens]
    def block(at: int) -> int:
        i = bisect.bisect_right(events, at) - 1
        return opens[i][1] if i >= 0 else -1
    found: list[tuple[int, str, int]] = []
    patterns = [FIELD] if path.endswith(".rs") else []
    patterns.append(KEY)
    for pattern in patterns:
        for m in pattern.finditer(text):
            at = m.start(1) - (1 if pattern is KEY else 0)  # a key's opening quote
            if at in code:
                found.append((at, m.group(1), block(at)))
    starts = [0, *(m.end() for m in re.finditer(r"\n", text))]
    return Shape(text, sorted(found), starts)


def _scan(path: str, text: str) -> tuple[set[int], list[tuple[int, int]]]:
    """The offsets in code that begin a token (a string's opening quote among them), and, at each
    brace in code, the block that is innermost after it: (offset, the offset of its `{`, or -1)."""
    rust, ts = path.endswith(".rs"), path.endswith((".ts", ".tsx"))
    quotes = "\"'`" if ts else '"'
    code: set[int] = set()
    opens: list[tuple[int, int]] = []
    stack: list[int] = []
    i, n = 0, len(text)
    while i < n:
        c = text[i]
        if c == "/" and text.startswith("//", i) and not path.endswith(".json"):
            j = text.find("\n", i)
            i = n if j < 0 else j
            continue
        if c == "/" and text.startswith("/*", i) and not path.endswith(".json"):
            j = text.find("*/", i + 2)
            i = n if j < 0 else j + 2
            continue
        if rust and c == "r" and (m := re.match(r'r(#*)"', text[i:i + 10])) and (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")):
            end = text.find('"' + m.group(1), i + len(m.group(0)))
            i = n if end < 0 else end + 1 + len(m.group(1))
            continue
        if rust and c == "'":
            m = re.match(r"'(?:\\.|\\u\{[0-9a-fA-F]+\}|[^\\'])'", text[i:i + 12])
            i += len(m.group(0)) if m else 1  # a char, or a lifetime's quote
            continue
        if c in quotes:
            code.add(i)
            j = i + 1
            while j < n and text[j] != c:
                j += 2 if text[j] == "\\" else 1
            i = j + 1
            continue
        if c == "{":
            code.add(i)
            stack.append(i)
            opens.append((i, i))
        elif c == "}":
            if stack:
                stack.pop()
            opens.append((i, stack[-1] if stack else -1))
        elif not c.isspace():
            code.add(i)
        i += 1
    return code, opens


# ---- The deep scripts ----------------------------------------------------------------------------

@dataclass
class Pins:
    """What one deep script pins: its comparisons of keys (each one's line, its names, and whether
    it pins the last key alone), and its values by name."""
    keys: list[tuple[int, frozenset[str], bool]] = field(default_factory=list)
    values: dict[tuple[str, str], int] = field(default_factory=dict)  # (name, number): the line

    def named(self) -> set[str]:
        return {n for _, names, _ in self.keys for n in names}


def _closing(text: str, at: int, opener: str, closer: str) -> int:
    depth = 0
    for j in range(at, min(len(text), at + 4000)):
        depth += text[j] == opener
        depth -= text[j] == closer
        if depth == 0:
            return j
    return -1


def pins_of(text: str) -> Pins:
    out = Pins()
    line = lambda at: text.count("\n", 0, at) + 1  # noqa: E731
    for pattern, opener, closer, names in ((OBJ_PIN, "{", "}", PIN_KEY), (LIST_PIN, "[", "]", PIN_ITEM)):
        for m in pattern.finditer(text):
            start = m.end() - 1
            end = _closing(text, start, opener, closer)
            if end < 0:
                continue
            body = text[start + 1:end]
            if opener == "{" and not re.search(r"[\w\"]\s*:", body.replace("\\", "")):
                continue  # `== {}`, or a jq object of no keys
            found = frozenset(next(g for g in k.groups() if g) for k in names.finditer(body))
            if found:  # not a list of numbers (`== [1280, 720]`): a value, which the value rule reads
                out.keys.append((line(start), found, False))
    for m in LAST_PIN.finditer(text):
        out.keys.append((line(m.start()), frozenset([m.group(1)]), True))
    for m in VALUE_PIN.finditer(text):
        out.values.setdefault((m.group(1), m.group(2)), line(m.start()))
    return out


LABEL = re.compile(r"^([ \t]+)([\w|.-]+)\)[ \t]*$", re.M)  # a `case` branch's label, alone on its line


def narrow(text: str, args: list[str]) -> str:
    """A script that several lines run, each with its mode (`runs.sh budget`), as one line sees it:
    the branches of its `case` for other modes blanked (their lines kept, empty, so that a pin's
    line is the file's). The whole text when no argument names a branch."""
    labels = list(LABEL.finditer(text))
    if not any(set(m.group(2).split("|")) & set(args) for m in labels):
        return text
    lines = text.split("\n")
    starts = [text.count("\n", 0, m.start()) for m in labels]
    for m, start, nxt in zip(labels, starts, [*starts[1:], None]):
        if set(m.group(2).split("|")) & set(args):
            continue
        indent = m.group(1)
        end = nxt if nxt is not None else len(lines)
        for i in range(start + 1, end):  # to the next label, or the `esac` at the label's indent
            if re.match(re.escape(indent[:-2] if len(indent) >= 2 else "") + r"esac\b", lines[i]):
                end = i
                break
        for i in range(start, end):
            lines[i] = ""
    return "\n".join(lines)


def scripts_of(listing: dict[str, list[str]], read) -> dict[str, dict[str, str]]:
    """Each deep line's scripts' texts by path: the files its command names under the repository
    (narrowed to the branch its arguments name), and the helpers beside them that those name (one
    level; not the gate's lib.sh, shared by every line). `listing` has each line's command's words,
    the repository's files as paths from its root; `read(path)` is a file's text, or None."""
    out: dict[str, dict[str, str]] = {}
    for name, words in listing.items():
        mine: dict[str, str] = {}
        paths = [w for w in words if "/" in w and not w.startswith("/")]
        args = [w for w in words if w not in paths]
        for p in paths:
            text = read(p)
            if text is None:
                continue
            mine[p] = narrow(text, args)
            here = p.rsplit("/", 1)[0]
            for helper in sorted(set(SCRIPT_HELPER.findall(text)) - {"lib.sh", "gate.sh"}):
                q = f"{here}/{helper}"
                if q not in mine and (t := read(q)) is not None:
                    mine[q] = t
        if mine:
            out[name] = mine
    return out


def argv_words(argv: str, root: str) -> list[str]:
    """A line's command's words (gatelib.sh's GATE_LIST=argv: each quoted), the repository's files
    among them as paths from its root, after the interpreter (`bash`, `python3`)."""
    words = [w.replace("'\\''", "'") for w in re.findall(r"'((?:[^']|'\\'')*)'", argv)]
    return [w[len(root) + 1:] if w.startswith(root + "/") else w for w in words[1:]]


# ---- The rules -----------------------------------------------------------------------------------

@dataclass
class Pick:
    line: str  # the deep line's name
    rarity: int  # how many deep scripts pin the name that picked it: fewer first
    why: str
    path: str  # the changed source that picked it


def changed_fields(hunks: list[Hunk], old_text, new_text) -> list[tuple[str, str, set[str], str | None]]:
    """(path, field, its siblings, the key it was added after when it is now its object's last) of
    each field or key a product source's hunk adds or removes, not one it moves (removed and added
    in the same file)."""
    out: list[tuple[str, str, set[str], str | None]] = []
    shapes: dict[tuple[str, str], Shape | None] = {}
    def shape(path: str, which: str) -> Shape | None:
        if (path, which) not in shapes:
            text = (old_text if which == "-" else new_text)(path)
            shapes[(path, which)] = shape_of(path, text) if text is not None else None
        return shapes[(path, which)]
    by_file: dict[str, dict[str, list[tuple[str, int]]]] = {}
    for h in hunks:
        if not SHAPE_SOURCE.match(h.path) or NOT_PRODUCT.search(h.path):
            continue
        mine = by_file.setdefault(h.path, {"-": [], "+": []})
        for tag in "-+":
            s = shape(h.path, tag)
            if s is None:
                continue
            for _, number in (h.removed if tag == "-" else h.added):
                mine[tag] += [(name, block) for name, block in s.at_line(number)]
    for path, mine in by_file.items():
        removed, added = {n for n, _ in mine["-"]}, {n for n, _ in mine["+"]}
        seen = set()
        for tag in "-+":
            s = shape(path, tag)
            for name, block in mine[tag] if s is not None else []:
                if name in removed and name in added or (name, block, tag) in seen or block < 0:
                    continue
                seen.add((name, block, tag))
                out.append((path, name, s.siblings(block) - {name}, s.before_last(name, block) if tag == "+" else None))
    return out


def changed_values(hunks: list[Hunk]) -> list[tuple[str, set[str], str, str]]:
    """(path, the line's names, the old number, the new) of each line that a hunk rewrites with one
    number changed and nothing else: a removed line, and an added one that is it with that number
    replaced."""
    out = []
    for h in hunks:
        if not VALUE_SOURCE.match(h.path):
            continue
        added = [t for t, _ in h.added]
        for text, _ in h.removed:
            numbers = list(NUMBER.finditer(text))
            for m in numbers:
                for a in added:
                    if not (a.startswith(text[:m.start()]) and a.endswith(text[m.end():])):
                        continue
                    new = a[m.start():len(a) - (len(text) - m.end())]
                    if NUMBER.fullmatch(new) and new != m.group(0):
                        out.append((h.path, set(WORD.findall(text)), m.group(0), new))
    return out


def select(hunks: list[Hunk], old_text, new_text, scripts: dict[str, dict[str, str]]) -> tuple[list[Pick], list[Pick]]:
    """The deep lines whose scripts pin what the change alters: those it runs (at most CAP, rarest
    first), and those it leaves."""
    pins = {line: {p: pins_of(t) for p, t in texts.items()} for line, texts in scripts.items()}
    by_script: dict[str, tuple[set[str], set[str]]] = {}  # a script that several lines run counts once
    for mine in pins.values():
        for script, pin in mine.items():
            keys, values = by_script.setdefault(script, (set(), set()))
            keys.update(pin.named())
            values.update(k for k, _ in pin.values)
    key_count: dict[str, int] = {}  # each name: how many deep scripts pin it
    value_count: dict[str, int] = {}
    for keys, values in by_script.values():
        for k in keys:
            key_count[k] = key_count.get(k, 0) + 1
        for k in values:
            value_count[k] = value_count.get(k, 0) + 1
    best: dict[str, Pick] = {}
    def offer(pick: Pick) -> None:
        if pick.line not in best or (pick.rarity, pick.why) < (best[pick.line].rarity, best[pick.line].why):
            best[pick.line] = pick
    for path, name, siblings, after in changed_fields(hunks, old_text, new_text):
        mine_names = siblings | {name}
        for line, mine in pins.items():
            for script, pin in mine.items():
                for at, names, last in pin.keys:
                    if last:  # `(keys | last) == "a"`: the change adds a key after `a`, at the end
                        if after in names:
                            offer(Pick(line, 0, f"shape: {script}:{at} pins {after!r} as the last key, and the "
                                       f"change adds {name!r} after it in {path}", path))
                        continue
                    held = names & mine_names
                    rare = sorted((key_count[n], n) for n in held if key_count[n] <= RARE and len(n) > 2)  # not `x`, `id`
                    if not rare or len(held) < 2 or 2 * len(held) < len(names):
                        continue
                    offer(Pick(line, rare[0][0], f"shape: {script}:{at} compares keys with "
                               f"{', '.join(repr(n) for n in sorted(held))}, beside {name!r} that the change adds or "
                               f"removes in {path}", path))
    for path, words, old, new in changed_values(hunks):
        for word in sorted(w for w in words if value_count.get(w, 0) and value_count[w] <= RARE):
            for line, mine in pins.items():
                for script, pin in mine.items():
                    if (word, old) in pin.values:
                        offer(Pick(line, value_count[word], f"value: {script}:{pin.values[(word, old)]} has "
                                   f"`.{word} == {old}`, and the change makes a line of {path} with {word!r} {new}", path))
    ranked = sorted(best.values(), key=lambda p: (p.rarity, p.line))
    return ranked[:CAP], ranked[CAP:]


# ---- Git and the checkout ------------------------------------------------------------------------

def git(root: Path, *args: str) -> str:
    return subprocess.run(["git", *args], cwd=root, check=True, capture_output=True, text=True).stdout


def text_at(root: Path, rev: str | None):
    """A file's text at `rev` (None: the working tree), or None where it isn't."""
    def read(path: str) -> str | None:
        if rev is None:
            f = root / path
            return f.read_text(errors="replace") if f.is_file() else None
        r = subprocess.run(["git", "show", f"{rev}:{path}"], cwd=root, capture_output=True, text=True)
        return r.stdout if r.returncode == 0 else None
    return read


def change(root: Path, base: str, rev: str | None) -> list[Hunk]:
    """The hunks of the change from `base` to `rev` (None: the working tree) in the sources the
    rules read."""
    diff = git(root, "diff", "-U3", "--no-color", "--no-ext-diff", "--no-renames", base, *([rev] if rev else []),
               "--", "crates", "web", "api/openapi.json")
    return hunks_of(diff)


def picks(root: Path, base: str, rev: str | None, listing, scripts_rev: str | None = None):
    """What `select` says of the change from `base` to `rev`, the deep lines' scripts read at
    `scripts_rev` (the checkout's when None and `rev` is None). `listing` is each deep line's
    command's files, or what makes them: called only when the change has a hunk the rules read."""
    hunks = change(root, base, rev)
    if not hunks:
        return [], []
    listing = listing() if callable(listing) else listing
    scripts = scripts_of(listing, text_at(root, scripts_rev if scripts_rev is not None else rev))
    return select(hunks, text_at(root, base), text_at(root, rev), scripts)


def _discover():
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import discover  # noqa: E402
    return discover


def deep_listing() -> dict[str, list[str]]:
    """Each deep line that only a run of every check has (`[deep]`, not after a measure), and its
    command's files, from the checkout's gate files: what discover.py gives `picks`."""
    d = _discover()
    return d.deep_scripts([c for c in d.discover(pins=False)["checks"] if d.pinnable(c)])


def cmd_select(a) -> int:
    root = Path(a.root).resolve()
    base = a.base or _discover().base()
    if not base:
        print("deep_pins.py: no main to compare the checkout with", file=sys.stderr)
        return 1
    run, left = picks(root, base, None, deep_listing)
    for p in run:
        print(f"{p.line}\t{p.why}")
    for p in left:
        print(f"# left (over the cap of {CAP}): {p.line}\t{p.why}")
    return 0


def cmd_why(a) -> int:
    """What discover.py says of NAME, for its log (gate-line.sh): why the change runs it before it
    merges, or nothing when the rules didn't pick it."""
    base = _discover().base()
    if base:
        run, left = picks(ROOT, base, None, deep_listing)
        for p in run:
            if p.line == a.name:
                print(f"{a.name} runs before this change merges, its scripts pinning what it alters (deep_pins.py): {p.why}")
                for q in left:
                    print(f"  over the cap of {CAP}, left to a run of every check: {q.line}: {q.why}")
    return 0


def cmd_backtest(a) -> int:
    """The rules over main's last N merges (its first-parent commits, those whose subject matches
    `--grep` when given; or the commits named): each merge's change against main before it, the
    deep lines' scripts as they were there."""
    root = Path(a.root).resolve()
    listing = deep_listing()
    revs = a.commits or git(root, "log", "--first-parent", f"-{a.n}", "--format=%H",
                            *([f"--grep={a.grep}"] if a.grep else []), a.main).split()
    rows = []
    for rev in revs:
        parents = git(root, "rev-list", "--parents", "-n1", rev).split()[1:]
        if not parents:  # the history's first commit: a change against nothing
            continue
        base = parents[0]
        run, left = picks(root, base, rev, listing, scripts_rev=base)
        subject = git(root, "log", "-1", "--format=%s", rev).strip()
        rows.append({"rev": rev[:9], "subject": subject[:70], "run": [p.line for p in run], "left": [p.line for p in left],
                     "why": [p.why for p in run], "left_why": [p.why for p in left]})
    if a.json:
        json.dump(rows, sys.stdout, indent=1)
        print()
        return 0
    for r in rows:
        print(f"{r['rev']} {len(r['run'])} run {len(r['left'])} left  {' '.join(r['run'])}  {r['subject'][:60]}")
        if a.verbose:
            for w in r["why"]:
                print(f"    {w}")
            for w in r["left_why"]:
                print(f"    left: {w}")
    if rows:
        none = sum(1 for r in rows if not r["run"])
        over = sum(1 for r in rows if r["left"])
        print(f"{len(rows)} merge(s): {none} picked no deep line ({100 * none / len(rows):.0f}%), "
              f"{len(rows) - none} picked one to {CAP}, {over} left some over the cap; "
              f"{sum(len(r['run']) for r in rows)} line runs in all")
    return 0


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(description=(__doc__ or "").split("\n\n")[0])
    sub = p.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("select", help="the deep lines the checkout's change pins, with why")
    s.add_argument("--root", default=str(ROOT))
    s.add_argument("--base", help="the commit the change is against (the merge base with origin/main)")
    s.set_defaults(fn=cmd_select)
    w = sub.add_parser("why", help="why the checkout's change runs a deep line, if it does (gate-line.sh's log)")
    w.add_argument("name")
    w.set_defaults(fn=cmd_why)
    b = sub.add_parser("backtest", help="the rules over main's merges")
    b.add_argument("--root", default=str(ROOT))
    b.add_argument("--main", default="origin/main")
    b.add_argument("-n", type=int, default=150)
    b.add_argument("--grep", help="only the commits whose subject matches this (git log's --grep)")
    b.add_argument("--json", action="store_true")
    b.add_argument("-v", "--verbose", action="store_true")
    b.add_argument("commits", nargs="*")
    b.set_defaults(fn=cmd_backtest)
    a = p.parse_args(argv)
    return a.fn(a)


if __name__ == "__main__":
    sys.exit(main())
