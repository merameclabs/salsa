#!/usr/bin/env python3
"""Lists Salsa's checks and the generated part of its area map, for `just gate` (tools/checks/run).

    discover.py            the checks and areas, as JSON: {"checks": [...], "areas": {...}}
    discover.py --lint     fails when a gate or an e2e spec file has no area, gates.toml is
                           wrong (a name that is no check's, a setting that is none), or a gate's
                           line that reads the tests' list or report isn't named for it

**Checks.** Each `check`, `measure` and `budget` line of a gate file is one check:

- `checks/NN-<name>/gate.sh`: the numbered gates, 00 to 57. The check is `NN.<line name>`, and
  its areas are in `gates.toml`, next to this file. A line that reads more than its gate's areas
  cover adds areas of its own there (`[lines]`), and may need no release build.
- `checks/<area>/gate.sh`: where new checks go. The check is `<area>.<line name>`, in that area
  (a `# areas: a b` line in the file names more).

What one line has of its own is in `gates.toml` too (`[lines."NAME"]`, `SETTINGS` below): more
areas, no release build, a `ceiling` of its own, `serial`, the lines it `needs` (a line of its gate
above it, or `00.web.install` or `00.web.build`: then no release build). So a new check
needs no edit here.

**What a check is, in the JSON.** `name`; `run`, a shell command that passes when it exits 0, run
at the checkout's top; `areas`, the areas whose change runs it (`*`: any change); `timeout`, in
seconds; `needs`, the setup steps that run before it; `setup`, for a step: it runs first, wherever
a check that needs it is to run, and nowhere else; `group`: the checks of one group run in order,
one at a time; `serial`: it runs after the ones that run side by side, by itself; `alone`: it
wants the machine to itself (a measure of time); `when = "main"`: only `just gate --all` runs it;
`ceiling`: how long it may typically take for a check that runs before a merge.

**A line that others need is a step.** A line whose output other lines of its gate run (the fuzz
binaries that `51.fuzz.build` makes, which `51.fuzz.smoke` and `51.fuzz.rate` run) is named in
their `needs`, and is then a `setup` check as gate 00's builds are. It has no tier of its own.

A gate's lines run in order, one at a time (they share servers and ports); gates run side by
side. A measure runs only in a run of every check, alone, so that it times a quiet machine
(`alone`), and so does a check that follows a measure in its gate (it may read what was
measured). A budget is a measure of what doesn't vary from run to run (a bundle's size, read from
what the build left): it runs before a merge as a check does, wherever it is in its gate. Gate 00
is the global bar and is listed here by hand: its builds are `setup` checks, and its e2e line is
`tools/checks/e2e.sh`.

**The Rust tests are built and listed once a run.** `00.tests.list` is a setup step: it builds the
test binaries and writes `cargo nextest list`'s answer to the run's directory. A line that runs
`require-rust-tests.sh` (a gate's `tests.required`) reads that file, so it `needs` that step and
no release build, and `00.rust.test` runs the binaries the step built. The step keeps the list
between runs, by what cargo read (tools/checks/rust-tests-cache): a run that changes no Rust input
copies it, and builds nothing.

**The web unit tests run once a run.** `00.web.unit.junit` is a setup step: it runs them as `npm
test` does and leaves node's JUnit report in the run's directory (gate 00's web-unit.sh).
`00.web.unit` and every line that runs require-web-tests.sh or a gate's web-unit-required.sh
(the `web.unit-required` lines) read it, so they `need` that step and no release build.

**A line that reads either is named for it** (`READERS`): `…tests-required` for the Rust tests'
list, `…web.unit-required` for the web tests' report. It is written where gatelib.sh sees the
script (not inside a `bash -c`), reads one of the two, and runs before a merge: above its gate's
measures, and not in `[deep]`. `map.lint` says so to the change that adds the line.

**Two tiers.** A change waits only for checks that are quick (`[checks] merge_seconds` in
`tools/checks/areas.toml`). The rest are deep: `just gate --all` runs them.

- A gate's line is deep when `gates.toml` lists it under `[deep]`, and so is every measure.
- A deep line with `merge_paths` (`[lines]` in `gates.toml`) runs before a merge all the same for
  a change to those paths alone: they are its areas (an area `merges-NAME` made here), and it has a
  ceiling of its own. `06.openapi.live` for `api/openapi.json`: every change to embed or jobs code
  would pay for it as a gate's line.
- `e2e` is the whole browser suite, each test three times: deep. `e2e.changed` is what a change
  runs of it: the spec files the change itself adds or edits, once.
- `00.rust.test` and `00.rust.clippy` take longer than the ceiling and stay before a merge,
  with a `ceiling` of their own: nothing else tells a change it broke the build or a unit test.
  Any other line that has to stay gets its `ceiling` in `gates.toml`.

**A deep line's first run is its change's.** A deep line or a measure that a change adds to a
gate file, or whose command it edits there, is that change's check: `just gate` runs it. "Edits"
is by what bash is given, not by the file's text (`commands`): the line's kind (a check made a
measure has to print JSON), its command after `--` with the gate's variables expanded, and a
measure's metrics; a comment or a timeout isn't one. The change is the checkout against where it
left main (the merge base with `origin/main`, or `main`), so only a gate file that differs from
its copy there is listed a second time, and a change that touches none pays two `git` calls. Such
a line's areas are its gate's own scripts alone (`gate-<id>`; `core` for gate 00's). A measure
has the machine to itself there too (`alone`). So a line can't merge having never passed.

**A deep line that pins what the change alters is its check too.** A deep line whose scripts
compare an object's keys or a value that the change alters (deep_pins.py's rules over the diff
and the deep lines' scripts, with no build) is that change's check as a first run is: at most
`deep_pins.CAP` of them, the rarest names first, each with a `why` (`deep_pins.py select` prints
it, and gate-line.sh at the top of the line's log). Its areas are its gate's own scripts and
`pins-NAME`, the source whose change picked it. A fault in deep_pins.py is a problem of
`map.lint`, and the checks are listed all the same.

**Areas.** `tools/checks/areas.toml` maps paths to areas by hand. Added here:

- `gate-<id>`: each gate file's own scripts, so that changing them runs that gate's checks. A gate
  that runs another gate's scripts is in that one's area too, through any number of libs: gate
  45's lib sources 31's, which sources 30's and so on to 05's, so gate 45 is in `gate-05` (`uses()`).
- Every file under `crates/` or `web/` that no feature area claims goes to `shared`: it runs the
  checks that cover a whole tree, and a run of every check covers the rest.
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import tomllib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
HERE = Path(__file__).resolve().parent
WHOLE_TREES = {"core", "area-map", "shared", "e2e-all", "rust", "web", "docs", "tools"}  # not feature areas

# Gate 00's lines. `setup` checks build what the others use, in this order.
BUILD = ["build.release"]
GATE_00 = {
    "devshell": {"areas": ["*"]},
    "toolchain": {"areas": ["*"]},
    "rust.fmt": {"areas": ["rust"]},
    # The checkout's target/ swept before a run's builds.
    "target.sweep": {"setup": True},
    "web.install": {"setup": True},
    "web.build": {"setup": True, "needs": ["00.web.install"]},
    # clippy compiles salsa-web, whose build script embeds web/dist.
    "rust.clippy": {"areas": ["rust"], "needs": ["00.web.build", "00.target.sweep"], "ceiling": 90},
    "build.release": {"setup": True, "needs": ["00.web.build", "00.target.sweep"]},
    # perf's binary: salsa-edge in one unit, as it ships (gate 00 says why). Only perf needs it.
    "build.perf": {"setup": True, "needs": ["00.build.release"]},
    # The test binaries embed web/dist as clippy's do. Listed after build.release, so built after it.
    "tests.list": {"setup": True, "needs": ["00.web.build", "00.target.sweep"]},
    "rust.test": {"areas": ["rust"], "needs": ["00.build.release", "00.tests.list"], "ceiling": 240},
    "rust.doctest": {"areas": ["rust"]},
    "rust.deny": {"areas": ["rust"]},
    "rust.unsafe-policy": {"areas": ["rust"]},
    "tests.required": {"areas": ["rust"]},
    "tests.no-skips": {"areas": ["rust", "web"], "needs": ["00.web.install"]},
    # The app's tests and @salsa/elements import the packages' built types, and @salsa/client its
    # codecs: web.build makes both (node_modules alone isn't enough).
    "web.typecheck": {"areas": ["web"], "needs": ["00.web.build"]},
    # One run of the web unit tests, and its JUnit report: web.unit and every web.unit-required line
    # read it. Its suites load the WASM codecs that web.build makes.
    "web.unit.junit": {"setup": True, "needs": ["00.web.build"]},
    "web.unit": {"areas": ["web"]},  # it reads the step's report: `needs` it, below
    "swp.vectors": {"areas": ["transport", "shared"], "needs": ["00.web.install"]},
    "serve.blackbox": {"areas": ["transport", "shared"], "needs": ["00.build.release"]},
    "e2e": None,  # replaced by e2e.sh, below
    "e2e.skeleton-test": {"areas": ["web"]},
    "perf": {"areas": ["transport"], "needs": ["00.build.release", "00.build.perf"]},
}


def glob_re(pattern: str) -> re.Pattern:
    """The area map's path globs: `**` crosses directories, `*` and `?` don't."""
    if pattern.endswith("/"):
        pattern += "**"
    out, i = "", 0
    while i < len(pattern):
        if pattern.startswith("**/", i):
            out, i = out + "(?:.*/)?", i + 3
        elif pattern.startswith("**", i):
            out, i = out + ".*", i + 2
        elif pattern[i] == "*":
            out, i = out + "[^/]*", i + 1
        elif pattern[i] == "?":
            out, i = out + "[^/]", i + 1
        else:
            out, i = out + re.escape(pattern[i]), i + 1
    return re.compile(out + r"\Z")


def globs_re(patterns: list[str]) -> re.Pattern:
    """Any of these globs, as one pattern: matched in one call, not one call a glob (a few
    thousand paths against an area's dozens of globs is most of map.lint's time otherwise)."""
    return re.compile("|".join(f"(?:{glob_re(p).pattern})" for p in patterns) or r"(?!)")


def tracked(*paths: str) -> list[str]:
    out = subprocess.run(["git", "ls-files", "-co", "--exclude-standard", "--", *paths], cwd=ROOT,
                         capture_output=True, text=True).stdout
    return [p for p in out.splitlines() if p]


def feature_areas() -> dict[str, list[re.Pattern]]:
    areas = tomllib.loads((ROOT / "tools/checks/areas.toml").read_text())["areas"]
    return {name: [globs_re(spec["paths"])] for name, spec in areas.items() if name not in WHOLE_TREES}


def areas_of(path: str, areas: dict[str, list[re.Pattern]]) -> list[str]:
    return [name for name, patterns in areas.items() if any(p.match(path) for p in patterns)]


NUMBERED = re.compile(r"checks/\d\d-[^/]+/gate\.sh\Z")  # a numbered gate's file: checks/NN-<name>/gate.sh


def numbered(gate: str) -> bool:
    """Whether a gate file is a numbered gate's (its id is `NN`, its areas are in gates.toml)."""
    return bool(NUMBERED.match(gate))


def gate_files() -> list[tuple[str, str]]:
    """(id, path) of every gate file: `NN` for a numbered gate's (checks/NN-<name>/gate.sh), the
    directory's name for an area's. The numbered ones first, in order."""
    out = []
    for path in sorted(ROOT.glob("checks/*/gate.sh")):
        gate = str(path.relative_to(ROOT))
        out.append((path.parent.name[:2] if numbered(gate) else path.parent.name, gate))
    return sorted(out, key=lambda found: not numbered(found[1]))


TESTS_LIST = "00.tests.list"  # the setup step that require-rust-tests.sh reads the list of
WEB_UNIT = "00.web.unit.junit"  # the setup step that require-web-tests.sh reads the report of
STEPS = {"tests-list": TESTS_LIST, "web-unit": WEB_UNIT}  # what a line reads (gatelib.sh's USES): its step


def lines(gate: str) -> list[tuple[str, str, int, list[str]]]:
    """A gate file's check, measure and budget lines: (kind, name, timeout, reads). `reads` names the
    setup steps whose output the line reads (gatelib.sh's `_gate_list` says which, STEPS): a line that
    runs require-rust-tests.sh reads the list of the Rust tests, and one that runs
    require-web-tests.sh (or a gate's web-unit-required.sh) the web unit tests' report."""
    proc = subprocess.run(["bash", gate], cwd=ROOT, env=list_env(gate), capture_output=True, text=True)
    if proc.returncode:
        sys.exit(f"discover.py: listing {gate} failed: {proc.stderr.strip()[-400:]}")
    out = []
    for line in proc.stdout.splitlines():
        kind, name, timeout, uses = line.split("\t")
        out.append((kind, name, int(timeout), [STEPS[u] for u in uses.split(",") if u]))
    return out


def list_env(gate: str, **more: str) -> dict[str, str]:
    """What a gate file is listed with (gatelib.sh's GATE_MODE=list): it runs nothing."""
    return dict(os.environ, REPO_ROOT=str(ROOT), GATE_MODE="list", GATE_ID="list", GATE_RESULTS="/dev/null",
                GATE_DIR=str((ROOT / gate).parent), GATE_LOGDIR="/dev/null", GATE_TMP="/dev/null",
                GATE_RUN_DIR="/dev/null", GATE_STAGE="any", **more)


def git(*args: str) -> subprocess.CompletedProcess:
    return subprocess.run(["git", *args], cwd=ROOT, capture_output=True, text=True)


def commands(gate: str, text: str | None = None) -> dict[str, tuple] | None:
    """What each line of a gate file runs, by its name: its kind, its command as bash is given it
    (after `--`, the gate's variables expanded: gatelib.sh's GATE_LIST=argv) and, for a measure,
    its metrics. `text` is the file as another commit has it: listed from stdin as the file of
    this checkout is, with the same paths, so that the two differ only where the lines do. None
    when it can't be listed (another commit's file may be one that this gatelib.sh can't read)."""
    proc = subprocess.run(["bash", "-s" if text is not None else gate], cwd=ROOT, env=list_env(gate, GATE_LIST="argv"),
                          input=text, stdin=None if text is not None else subprocess.DEVNULL,
                          capture_output=True, text=True)
    if proc.returncode:
        return None
    out: dict[str, list] = {}
    for line in proc.stdout.splitlines():
        kind, name, _, _, argv = line.split("\t")
        if kind == "metric":
            out.setdefault(name, ["", "", []])[2].append(argv)
        else:
            out[name] = [kind, argv, out.get(name, ["", "", []])[2]]
    return {name: (kind, argv, tuple(metrics)) for name, (kind, argv, metrics) in out.items()}


def base() -> str:
    """Where the checkout left main: the commit its change is compared with (the merge base of
    HEAD and `origin/main`, or `main` without one). '' when there is none: not a git checkout, or
    one with no main (a scratch tree of the tests)."""
    for ref in ("origin/main", "main"):
        if git("rev-parse", "-q", "--verify", f"{ref}^{{commit}}").returncode == 0:
            found = git("merge-base", ref, "HEAD")
            return found.stdout.strip() if found.returncode == 0 else ""
    return ""


def first_runs(gates: list[str]) -> dict[str, set[str]]:
    """The lines that the checkout's change adds to each gate file, or edits the command of (the
    module's text, "A deep line's first run is its change's"): the gate file's path, and the
    lines' names in it. Only a gate file that differs from its copy at the base is looked at."""
    sha = base()
    if not sha or not gates:
        return {}
    differs = git("diff", "--name-only", "--no-renames", sha, "--", *gates)
    untracked = git("ls-files", "--others", "--exclude-standard", "--", *gates)
    if differs.returncode or untracked.returncode:
        said = (differs.stderr or untracked.stderr).strip()[-400:]
        sys.exit(f"discover.py: can't compare the gate files with {sha[:12]}: {said}")
    out = {}
    for gate in sorted({*differs.stdout.splitlines(), *untracked.stdout.splitlines()}.intersection(gates)):
        mine = commands(gate)
        if mine is None:
            continue  # `lines` has said why the file can't be listed, and ended the run
        then = git("show", f"{sha}:{gate}")
        before = (commands(gate, then.stdout) if then.returncode == 0 else None) or {}  # no file there: every line is new
        out[gate] = {name for name, line in mine.items() if before.get(name) != line}
    return out


# A path to a numbered gate's scripts, as a gate's files name it: the gate, and the file if one is named.
GATE_PATH = re.compile(r"checks/(\d\d)-([\w.-]+)(?:/([\w./-]*[\w-]))?")


def uses(gate: str) -> set[str]:
    """Ids of the numbered gates whose scripts this gate runs: those its own files name, and
    those that what it names names in turn, to the end. A gate's `lib.sh` is followed whenever
    the gate is named (its scripts source it), and so is any other script named by path (not a
    gate file: naming one runs none of its scripts).
    Gate 45's lib sources 31's, which sources 30's, and so on to 05's: so gate 45 uses all of them."""
    here = (ROOT / gate).parent  # a gate's scripts are beside it
    todo = [ROOT / gate, *(p for p in here.rglob("*") if p.is_file() and "__pycache__" not in p.parts)]
    seen, found = set(todo), set()
    while todo:
        try:
            text = todo.pop().read_text()
        except (UnicodeDecodeError, OSError):
            continue
        for gid, name, script in GATE_PATH.findall(text):
            found.add(gid)
            other = ROOT / "checks" / f"{gid}-{name}"
            for path in (other / "lib.sh", *([other / script] if script and script != "gate.sh" else [])):
                if path.is_file() and path not in seen:
                    seen.add(path)
                    todo.append(path)
    return found


def number(value) -> bool:
    return isinstance(value, (int, float)) and not isinstance(value, bool) and value > 0


# What `[lines."NAME"]` in gates.toml may set for a gate's line: each setting, what it has to be,
# and that in words. `map.lint` fails on any other key, and on a value that isn't one.
SETTINGS = {
    "areas": (lambda v: isinstance(v, list) and bool(v) and all(isinstance(a, str) for a in v), "a list of areas"),
    "build": (lambda v: isinstance(v, bool), "true or false"),
    "reads": (lambda v: isinstance(v, str) and bool(v.split()), "a command"),
    "ceiling": (number, "seconds, over 0"),
    "serial": (lambda v: isinstance(v, bool), "true or false"),
    "needs": (lambda v: isinstance(v, list) and bool(v) and all(isinstance(n, str) for n in v),
              "a list of lines of its gate, above it"),
    "merge_paths": (lambda v: isinstance(v, list) and bool(v) and all(isinstance(g, str) and g.strip() for g in v),
                   "a list of path globs"),
}
MERGES = "merges-"  # the area discover.py makes of a deep line's `merge_paths`: `merges-NAME`
# Gate 00's steps a gate's line may name in `needs`: what they leave in the checkout. A line that
# names one needs it and no release build. tools/checks/line --plan runs it when the checkout's
# output is current: node_modules for web.install, and for web.build only the codecs (so a gate's
# line names web.build only when the codecs are all it reads of it, not web/dist or a package's dist).
CHECKOUT_STEPS = ("00.web.install", "00.web.build")


def needs_of(line: dict) -> list[str]:
    """The lines a line `needs` (gates.toml), when the setting is one: `map.lint` names one that isn't."""
    value = line.get("needs")
    return list(value) if SETTINGS["needs"][0](value) else []


def settings_problems(gates_toml: dict, gate_ids: set[str], line_names: set[str]) -> list[str]:
    """What is wrong in gates.toml itself (`map.lint`): a change to that file runs this and
    discover.py's tests, not every check, so what it can get wrong is refused here."""
    out, where = [], "tools/checks/gates.toml"
    for gid, mine in gates_toml.get("gates", {}).items():
        if gid not in gate_ids or gid == "00":
            out.append(f"{where}: `[gates]` lists `{gid}`, which is no numbered gate's file (checks/{gid}-*/gate.sh)")
        if not SETTINGS["areas"][0](mine):
            out.append(f"{where}: `[gates]` gives `{gid}` no areas: {mine!r}")
    for name, line in gates_toml.get("lines", {}).items():
        if name.startswith("00."):
            out.append(f"{where}: `[lines]` has `{name}`: gate 00's lines are set in discover.py (GATE_00)")
        elif name not in line_names:
            out.append(f"{where}: `[lines]` has `{name}`, which is no gate's line (`just gate --list` has the names)")
        for key, value in line.items():
            if key not in SETTINGS:
                out.append(f"{where}: `[lines.\"{name}\"]` sets `{key}`, which is no setting ({', '.join(SETTINGS)})")
            elif not SETTINGS[key][0](value):
                out.append(f"{where}: `[lines.\"{name}\"]` sets `{key}` to {value!r}: it is {SETTINGS[key][1]}")
    return out


def merge_paths_problems(check: dict, line: dict, deep: set[str], main_only: bool, lint: bool) -> list[str]:
    """What is wrong with a line's `merge_paths` (`map.lint`): it is for a line of `[deep]` that
    runs before a merge only when the change touches one of the paths (06.openapi.live, for a change to
    api/openapi.json), so that line needs a ceiling of its own, and each glob a file it matches."""
    name, where = check["name"], "tools/checks/gates.toml"
    if not SETTINGS["merge_paths"][0](line["merge_paths"]):
        return []  # settings_problems says what the value is to be
    if main_only:
        return [f"{where}: `{name}` sets `merge_paths`, and runs in a run of every check only (a measure, a line after "
                f"one, or a step): `merge_paths` is for a line of `[deep]`"]
    if name not in deep:
        return [f"{where}: `{name}` sets `merge_paths`, and isn't in `[deep]`: a change runs it for its areas "
                f"already. `merge_paths` is for a deep line that a change to those paths alone should run"]
    out = []
    if "ceiling" not in line:
        out.append(f"{where}: `{name}` sets `merge_paths` and no `ceiling`: it is deep for taking over "
                   f"`merge_seconds`, so a change that runs it needs a ceiling of its own")
    if lint:
        files = tracked()
        out += [f"{where}: `{name}`'s `merge_paths` has `{glob}`, which matches no file: no change would run it "
                f"for that" for glob, pattern in ((g, glob_re(g)) for g in line["merge_paths"])
                if not any(pattern.match(f) for f in files)]  # each glob compiled once, not once a file
    return out


def spec_areas(areas: dict[str, list[re.Pattern]]) -> dict[str, list[str]]:
    return {p: areas_of(p, areas) for p in tracked("web/tests/e2e") if p.endswith(".spec.ts")}


def read_paths(command: str) -> subprocess.CompletedProcess:
    """A line's `reads` command run: the paths it prints, one a line."""
    return subprocess.run(command.split(), cwd=ROOT, capture_output=True, text=True)


def reads_problems(name: str, command: str, mine: list[str]) -> list[str]:
    """What a line reads (its `reads` command in gates.toml) that none of its areas claims."""
    config = tomllib.loads((ROOT / "tools/checks/areas.toml").read_text())["areas"]
    claimed = globs_re([p for a in mine if a in config for p in config[a]["paths"]])
    proc = read_paths(command)
    if proc.returncode:
        return [f"{name}: its `reads` in tools/checks/gates.toml failed: {proc.stderr.strip()[-300:]}"]
    missed = [p for p in proc.stdout.splitlines() if p and not claimed.match(p)]
    return [f"{name} reads {p}, which none of its areas ({', '.join(mine)}) claims: a change to it wouldn't "
            f"run the check before it merges" for p in missed[:20]]


# The lines that read what a setup step left in the run: the step, what it left, the scripts that
# read it, and how such a line's name ends (the first is the area gates' way, the second the numbered gates').
READERS = {
    TESTS_LIST: ("the list of the Rust tests", ("require-rust-tests.sh",), ("tests-required", "tests.required")),
    WEB_UNIT: ("the web unit tests' report", ("require-web-tests.sh", "web-unit-required.sh"),
               ("web.unit-required", "web.unit.required")),
}
WHOLE = "00.web.unit"  # it reads the whole report (`--all`), and is named for that


def renamed(name: str, ending: str, taken: set[str]) -> str:
    """A name for a line that ends as what it reads asks: its own with the last part replaced, or
    added to when the gate has a line of that name."""
    short = ".".join([*name.split(".")[:-1], ending])
    return f"{name}.{ending}" if short in taken else short


def reader_problems(gate: str, gid: str, names: set[str], readers: list[tuple[str, list[str], str]]) -> list[str]:
    """What is wrong with a gate's lines that read a setup step's output (`map.lint`). `readers` has
    each one's name in the gate, the steps it reads, and why a change doesn't run it ("" when it
    does, or `measure` or `deep`). test_discover.py holds the same of the whole tree, but runs for a
    change to the map only: every change runs the lint, so the change that adds such a line is told,
    and not the next one to edit the map."""
    out, text = [], (ROOT / gate).read_text()
    for name, reads, late in readers:
        full = f"{gid}.{name}"
        if len(set(reads)) > 1:
            out.append(f"{gate}: `{full}` runs require-rust-tests.sh and require-web-tests.sh both: a line reads one "
                       f"of the two and is named for it. Make it two lines, one that ends `{READERS[TESTS_LIST][2][0]}` "
                       f"and one that ends `{READERS[WEB_UNIT][2][0]}`")
            continue
        what, scripts, endings = READERS[reads[0]]
        if not full.endswith(endings) and full != WHOLE:
            out.append(f"{gate}: `{full}` runs {scripts[0]}, and a line that does is named to end `{endings[0]}` (or "
                       f"`{endings[1]}`): rename the line `{name}` to `{renamed(name, endings[0], names)}`, say")
        if late == "measure":
            out.append(f"{gate}: `{full}` follows a measure in its gate, so only a run of every check would have it: it "
                       f"reads {what} and is quick, so it runs before a merge. Move the line above the gate's first measure")
        elif late == "deep":
            out.append(f"tools/checks/gates.toml: `[deep]` lists `{full}`, which reads {what} and is quick: it runs "
                       f"before a merge. Take it out of `[deep]`")
    for step, (what, scripts, _) in READERS.items():
        there, ran = sum(text.count(f'/{s}"') for s in scripts), len([1 for _, reads, _ in readers if step in reads])
        if there != ran:
            out.append(f"{gate}: has `/{scripts[0]}\"` {there} times, and {ran} of its lines run it: a line runs it as "
                       f"`check NAME -- bash \"$C0/{scripts[0]}\" …`, where gatelib.sh sees it and the line gets the step "
                       f"that makes {what} (not inside a `bash -c`, once a line, and with the quote nowhere else)")
    return out


PINS = "pins-"  # the area discover.py makes of the sources whose change made a deep line its check: `pins-NAME`


def pinnable(check: dict) -> bool:
    """A gate's line that only a run of every check has and that may run beside others: a line of `[deep]`
    (not a measure, nor a check after one, which time a quiet machine; not gate 00's, `core`'s)."""
    return (check.get("when") == "main" and not check.get("alone") and "group" in check
            and not check["name"].startswith("00."))


def deep_pins():
    """deep_pins.py, imported when it is needed: a fault in it fails `map.lint`, and lists every
    check all the same (`discover`)."""
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import deep_pins as module  # noqa: E402
    return module


def deep_scripts(checks: list[dict]) -> dict[str, list[str]]:
    """Each of these lines' command's words, its files as paths from the repository's root
    (gatelib.sh's GATE_LIST=argv): what deep_pins.py reads of it."""
    gates = sorted({c["run"].split()[2] for c in checks})
    with ThreadPoolExecutor(max_workers=os.cpu_count() or 4) as pool:
        argv = dict(zip(gates, pool.map(commands, gates)))
    out = {}
    for c in checks:
        gate, line = c["run"].split()[2:4]
        found = (argv.get(gate) or {}).get(line)
        if found:
            out[c["name"]] = deep_pins().argv_words(found[1], str(ROOT))
    return out


def pinned(checks: list[dict]) -> tuple[list, list]:
    """The deep lines whose scripts pin what the checkout's change alters (deep_pins.py, "Deep lines
    that pin what a change alters"): those it runs, and those over the cap. Nothing on main
    (its change is empty) or with no main."""
    sha = base()
    candidates = [c for c in checks if pinnable(c)]
    if not sha or not candidates:
        return [], []
    return deep_pins().picks(ROOT, sha, None, lambda: deep_scripts(candidates))


def discover(lint: bool = False, pins: bool = True) -> dict:
    areas = feature_areas()
    gates_toml = tomllib.loads((HERE / "gates.toml").read_text())
    table, by_line = gates_toml["gates"], gates_toml.get("lines", {})
    deep = set(gates_toml.get("deep", {}).get("lines", []))
    # A line that another line needs is a step: it runs first, wherever one that needs it runs.
    steps = {n for line in by_line.values() for n in needs_of(line)}
    checks, extra, problems, numbered_ids = [], {}, [], set()
    gates = gate_files()
    # Each gate file is listed by a bash of its own (gatelib.sh in GATE_MODE=list): side by side.
    with ThreadPoolExecutor(max_workers=os.cpu_count() or 4) as pool:
        listings = dict(zip((gate for _, gate in gates), pool.map(lines, (gate for _, gate in gates))))
    new = first_runs([gate for _, gate in gates])  # what the change adds to a gate file, or edits the command of
    for gid, gate in gates:
        if numbered(gate):
            numbered_ids.add(gid)
        directory = str(Path(gate).parent)
        own = f"gate-{gid}"
        if gid != "00":
            extra[own] = [gate, f"{directory}/**"]
        if not numbered(gate):
            named = re.search(r"^# areas:(.*)$", (ROOT / gate).read_text(), flags=re.M)
            mine = sorted({gid, *(named.group(1).split() if named else [])})
        else:
            mine = table.get(gid)
            if mine is None and gid != "00":
                problems.append(f"{gate}: no areas in tools/checks/gates.toml")
                mine = ["*"]
        measured = False
        used = [f"gate-{u}" for u in uses(gate) if u not in (gid, "00")] if gid != "00" else []
        listed, readers, above = listings[gate], [], set()
        for kind, name, timeout, reads in listed:
            measured = measured or kind == "measure"
            alone = kind == "measure" or (measured and kind == "check")
            step = gid != "00" and f"{gid}.{name}" in steps
            run = f"bash tools/checks/gate-line.sh {gate} {name}"
            check = {"name": f"{gid}.{name}", "run": run, "timeout": timeout + 60, "group": own}
            setting = by_line.get(check["name"], {})  # what gates.toml's `[lines]` sets for it
            if gid == "00":
                special = GATE_00.get(name, {"areas": ["*"]})
                if special is None:
                    continue
                check.update(special)
                if check.get("setup"):
                    check.pop("group")
                elif reads:
                    check["needs"] = [*check.get("needs", []), *reads]
            else:
                line = setting
                check.update(areas=sorted({*mine, own, *line.get("areas", []), *used}))
                in_checkout = [n for n in needs_of(line) if n in CHECKOUT_STEPS]
                if reads:  # it reads what a setup step left in the run (the tests' list, their report), and runs no binary
                    check["needs"] = reads
                elif line.get("build", not in_checkout):  # one that names a gate 00 step: no build, unless `build = true`
                    check["needs"] = ["00.build.release"]
                for need in needs_of(line):
                    if need in above or need in CHECKOUT_STEPS:
                        check["needs"] = [*check.get("needs", []), need]
                    else:
                        problems.append(f"tools/checks/gates.toml: `{check['name']}` needs `{need}`, which is no "
                                        f"`check` line of its gate above it (and above the gate's measures), nor "
                                        f"one of gate 00's steps {', '.join(CHECKOUT_STEPS)}")
                # What the line has of its own: longer than `merge_seconds` and still before a
                # merge, or never beside another check.
                check.update({key: line[key] for key in ("ceiling", "serial") if key in line})
                if lint and isinstance(line.get("reads"), str):
                    problems += reads_problems(check["name"], line["reads"], check["areas"])
            if step:  # it runs wherever a line that needs it does, and nowhere else: it has no tier
                check["setup"] = True
                if check["name"] in deep:
                    problems.append(f"tools/checks/gates.toml: `[deep]` lists `{check['name']}`, which other lines "
                                    f"need: it is a step, and runs wherever one of them does. Take it out of `[deep]`")
                if kind == "check" and not alone:
                    above.add(check["name"])
            elif alone:  # a measure, or a check after one in its gate, which may read what it measured
                # Alone on a quiet machine, its scratch stays on the disk (gate-line.sh says why).
                check.update(when="main", serial=True, alone=True, run=f"{run} disk")
            elif check["name"] in deep and SETTINGS["merge_paths"][0](setting.get("merge_paths")):
                # Deep, but a change that touches one of these paths runs it: the paths are its
                # whole area before a merge, and a run of every check has it whatever changed.
                extra[f"{MERGES}{check['name']}"] = list(setting["merge_paths"])
                check["areas"] = [f"{MERGES}{check['name']}"]
            elif check["name"] in deep:  # too slow for a change to wait for: a run of every check has it
                check.update(when="main")
            if "merge_paths" in setting:
                problems += merge_paths_problems(check, setting, deep, alone or step, lint)
            if check.get("when") == "main" and "ceiling" in setting:
                problems.append(f"tools/checks/gates.toml: `{check['name']}` has a `ceiling` and runs in a run of every "
                                f"check only (a measure, or a line of `[deep]`): a ceiling is for a check before a merge")
            if reads:
                readers.append((name, reads, "measure" if alone else "deep" if check.get("when") == "main" else ""))
            if name in new.get(gate, ()) and (check.get("when") == "main" or check.get("areas") == [f"{MERGES}{check['name']}"]):
                # A deep line that the change adds, or edits the command of: its first run is
                # this change's, before it merges. Its areas are its gate's own scripts alone
                # (with its `merge_paths`, when it has them); without a ceiling of its own it
                # may take as long as its limit, and a measure keeps the machine to itself.
                # (Gate 00's file has no area of its own: it is `core`'s.)
                check.pop("when", None)
                check["areas"] = sorted({own if gid != "00" else "core", *(a for a in check["areas"] if a.startswith(MERGES))})
                check.setdefault("ceiling", timeout)
            checks.append(check)
        problems += reader_problems(gate, gid, {name for _, name, _, _ in listed}, readers)
    if pins:
        try:
            run, left = pinned(checks)
        except Exception as e:  # noqa: BLE001 (a fault here mustn't stop every check from being listed)
            run, left = [], []
            problems.append(f"tools/checks/deep_pins.py failed, so no deep line that pins the change runs before it "
                            f"merges: {type(e).__name__}: {e}")
        by_name = {c["name"]: c for c in checks}
        over = "; ".join(f"{p.line} ({p.why})" for p in left)
        for pick in run:
            # A deep line whose scripts pin what the change alters: this change's check, once, as a
            # line the change adds is. Its areas are its gate's own scripts and the sources whose
            # change picked it (`pins-NAME`).
            check = by_name[pick.line]
            check.pop("when", None)
            extra[f"{PINS}{pick.line}"] = [pick.path]
            check["areas"] = sorted({check["group"], f"{PINS}{pick.line}"})
            check.setdefault("ceiling", check["timeout"] - 60)
            check["why"] = pick.why + (f". Over the cap of {deep_pins().CAP}, left to a run of every check: {over}" if over else "")
    specs = spec_areas(areas)
    problems += [f"{path}: in no feature area of tools/checks/areas.toml, so only a change to `core` or `e2e-all` "
                 f"runs it before a merge" for path, mine in specs.items() if not mine]
    browser = {"serial": True, "areas": sorted({"e2e-all", *(a for mine in specs.values() for a in mine)}),
               "needs": ["00.build.release"]}
    # The whole suite, each test three times: deep. Before a merge, the change's own spec files,
    # once (its time is the change's, so its ceiling is its own).
    # The whole suite has the machine to itself (`alone`), as the measures do, in every scope: e2e.sh
    # gives it six workers there, and a change's part of it three.
    # What keeps the whole suite under its timeout as specs are added is e2e.sh's comment: its
    # workers, and tools/checks/e2e-room, which fails when a run of it passes 80% of the timeout.
    # The whole suite's `video` server is a build with Salsa's own H.264 (web/tests/e2e/global-setup.ts),
    # which gate 36's step makes; a change's part builds it itself when it runs a test on that server.
    checks.append({"name": "e2e", "run": "bash tools/checks/e2e.sh", "timeout": 2400, "when": "main", "alone": True,
                   **browser, "needs": [*browser["needs"], "36.build.h264"]})
    checks.append({"name": "e2e.changed", "run": "bash tools/checks/e2e.sh changed", "timeout": 1200, "ceiling": 300,
                   **browser})
    known = {c["name"] for c in checks}
    problems += settings_problems(gates_toml, numbered_ids, {c["name"] for c in checks if "group" in c})
    problems += [f"tools/checks/gates.toml: `[deep]` lists `{name}`, which is no check's name" for name in sorted(deep - known)]
    checks.append({"name": "map.lint", "run": "python3 -I tools/checks/discover.py --lint", "areas": ["*"]})
    # What no feature area claims under crates/ and web/ is `shared` (the config says what that means).
    config = tomllib.loads((ROOT / "tools/checks/areas.toml").read_text())["areas"]
    if lint:
        # The checks' own tooling is in `tools` like every tool, whose checks don't run it: each
        # file of it is given an area that does (`core`, when it decides what runs and how).
        own = {**areas, **{name: [globs_re(config[name]["paths"])] for name in ("core", "area-map") if name in config}}
        problems += [f"{path}: in no area of tools/checks/areas.toml but `tools`: give it one whose checks run it "
                     f"(`core`, if it decides which checks run and how)"
                     for path in tracked("tools/checks") if (ROOT / path).exists() and not areas_of(path, own)]
    named = globs_re([p for name in ("core", "shared", "e2e-all") for p in config[name]["paths"]])
    unclaimed = [p for p in tracked("crates", "web") if not areas_of(p, areas) and not named.match(p)]
    extra["shared"] = sorted({*config["shared"]["paths"], *unclaimed})
    return {"checks": checks, "areas": extra, "problems": problems, "specs": specs}


def main() -> int:
    found = discover(lint=sys.argv[1:2] == ["--lint"])
    if sys.argv[1:2] == ["--lint"]:
        for line in found["problems"]:
            print(line)
        return 1 if found["problems"] else 0
    json.dump({"checks": found["checks"], "areas": found["areas"]}, sys.stdout)
    return 0


if __name__ == "__main__":
    sys.exit(main())
