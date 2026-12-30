"""discover.py's area map: a gate is in the area of every gate whose scripts it runs, however deep.
And its two tiers: what a change waits for before it merges, and what a run of every check has.
And the first run of a line of the second tier, which is a check of the change that adds it.

    python3 -m unittest discover -s tools/checks -p 'test_discover.py'
"""

import os
import re
import shlex
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import discover  # noqa: E402


def write(root: Path, path: str, text: str) -> None:
    (root / path).parent.mkdir(parents=True, exist_ok=True)
    (root / path).write_text(text)


class Uses(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.real, discover.ROOT = discover.ROOT, self.root
        r = self.root
        # 45's lib sources 31's, which sources 05's.
        write(r, "checks/05-jobs/gate.sh", "check a -- true\n")
        write(r, "checks/05-jobs/lib.sh", "wait_for() { :; }\n")
        write(r, "checks/31-watch/gate.sh", "check a -- true\n")
        write(r, "checks/31-watch/lib.sh", 'source "$REPO_ROOT/checks/05-jobs/lib.sh"\n')
        write(r, "checks/45-rungs/gate.sh", 'check a -- bash "$C/rdp.sh"\n')
        write(r, "checks/45-rungs/lib.sh", 'source "$REPO_ROOT/checks/31-watch/lib.sh"\n')
        write(r, "checks/45-rungs/rdp.sh", 'source "$REPO_ROOT/checks/45-rungs/lib.sh"\n')
        # 24 is named by a script of its, not its lib: that script names 30.
        write(r, "checks/24-vnc/lib.sh", "probe_done() { :; }\n")
        write(r, "checks/24-vnc/demo.sh", 'C30=$REPO_ROOT/checks/30-desk\n')
        write(r, "checks/30-desk/lib.sh", "")
        write(r, "checks/50-uses-demo/gate.sh", 'check a -- bash "$REPO_ROOT/checks/24-vnc/demo.sh"\n')
        # Two libs that source each other end.
        write(r, "checks/60-loop/lib.sh", 'source "$REPO_ROOT/checks/61-loop/lib.sh"\n')
        write(r, "checks/61-loop/lib.sh", 'source "$REPO_ROOT/checks/60-loop/lib.sh"\n')
        write(r, "checks/62-loop/gate.sh", 'source "$REPO_ROOT/checks/60-loop/lib.sh"\n')
        # A new gate's scripts are beside its gate.sh.
        write(r, "checks/app/gate.sh", 'check a -- bash "$C/thumbs.sh"\n')
        write(r, "checks/app/thumbs.sh", 'source "$REPO_ROOT/checks/45-rungs/lib.sh"\n')

    def tearDown(self):
        discover.ROOT = self.real
        self.tmp.cleanup()

    def test_follows_libs_to_the_end(self):
        self.assertEqual(discover.uses("checks/45-rungs/gate.sh"), {"05", "31", "45"})

    def test_follows_a_named_script(self):
        self.assertEqual(discover.uses("checks/50-uses-demo/gate.sh"), {"24", "30"})

    def test_a_cycle_ends(self):
        self.assertEqual(discover.uses("checks/62-loop/gate.sh"), {"60", "61"})

    def test_a_new_gate_reads_its_scripts_beside_it(self):
        self.assertEqual(discover.uses("checks/app/gate.sh"), {"05", "31", "45"})

    def test_a_gate_that_names_none(self):
        self.assertEqual(discover.uses("checks/05-jobs/gate.sh"), set())


_repo: dict = {}
_listed: dict = {}  # each gate file's lines, as bash listed them: the edits below are to gates.toml alone
LINES = discover.lines


def listed(gate: str):
    """discover.lines(gate), listed once for all the tests: a listing is a bash that sources
    gatelib.sh, and reads the gate file and nothing of gates.toml, so an edit there changes none."""
    if gate not in _listed:
        _listed[gate] = LINES(gate)
    return _listed[gate]


FIRST_RUNS = discover.first_runs
PINNED = discover.pinned
# What else a listing finds out of gates.toml, found once for all the tests too: git's list of the
# files, the gates whose scripts each gate runs (its files, read), and the paths each `reads`
# command prints (a script over the repository's files). None reads gates.toml, the only file
# the tests below edit, so each is the same for every edit. Keyed by the root, whatever it is.
SAME = {name: getattr(discover, name) for name in ("tracked", "uses", "read_paths")}
_same: dict = {}


def once(name: str):
    def call(*args):
        key = (name, str(discover.ROOT), args)
        if key not in _same:
            _same[key] = SAME[name](*args)
        return _same[key]
    return call


def on_the_repo(edit=None) -> dict:
    """discover.py's listing of the repository with the lint, gates.toml edited by `edit` (which
    changes the parsed file in place), and each gate listed once for all the tests. As main lists
    it: with no line's first run, which is the checkout's change's (a deep line it adds is the
    change's check on its branch, FirstRuns below, and these tests are of the two tiers), and with
    no deep line that the change's diff pins (FirstRuns too)."""
    real = discover.tomllib.loads

    def loads(text):
        out = real(text)
        if edit and "gates" in out:  # gates.toml, not the config
            edit(out)
        return out

    discover.tomllib.loads, discover.lines, discover.first_runs = loads, listed, lambda gates: {}
    discover.pinned = lambda checks: ([], [])
    for name in SAME:
        setattr(discover, name, once(name))
    try:
        return discover.discover(lint=True)
    finally:
        discover.tomllib.loads, discover.lines, discover.first_runs = real, LINES, FIRST_RUNS
        discover.pinned = PINNED
        for name, function in SAME.items():
            setattr(discover, name, function)


def repo() -> dict:
    """discover.py's listing of the repository as it is, with the lint: made once for all the tests."""
    if not _repo:
        _repo.update(on_the_repo())
    return _repo


class TheRepo(unittest.TestCase):
    """The same, on the repository itself."""

    def test_45_is_in_the_areas_of_the_libs_it_sources(self):
        uses = discover.uses("checks/45-v-watch-rungs-watchers-stills/gate.sh")
        self.assertTrue({"05", "24", "30", "31"} <= uses, uses)

    def test_this_checkouts_listing_is_mains_but_for_its_changes_first_runs(self):
        # What `just gate` is given here, on a branch that may add a deep line or a measure (the tests
        # below read the listing as main has it; `map.lint` is this one's lint): the same checks,
        # each as main lists it, a first run of this checkout's change, or a deep line whose scripts
        # pin what the change alters (deep_pins.py).
        live = discover.discover()
        pinned = {p.line: p for p in discover.pinned(repo()["checks"])[0]}
        self.assertEqual(live["areas"], {**repo()["areas"], **{f"pins-{n}": [p.path] for n, p in pinned.items()}})
        self.assertEqual([c["name"] for c in live["checks"]], [c["name"] for c in repo()["checks"]])
        gates = dict((gate, gid) for gid, gate in discover.gate_files())
        new = {f"{gates[gate]}.{name}" for gate, names in discover.first_runs(list(gates)).items() for name in names}
        for mine, main in zip(live["checks"], repo()["checks"]):
            if mine == main:
                continue
            name, own = mine["name"], mine["group"] if not mine["name"].startswith("00.") else "core"
            if name in pinned and name not in new:
                self.assertEqual(mine, {**{k: v for k, v in main.items() if k != "when"}, "ceiling": main["timeout"] - 60,
                                        "areas": [own, f"pins-{name}"], "why": mine["why"]})
                continue
            self.assertIn(name, new)  # a line of a gate file that this checkout's change adds, or edits the command of
            self.assertTrue(main.get("when") == "main" or main["areas"] == [f"merges-{name}"], main)
            self.assertEqual(mine, {**{k: v for k, v in main.items() if k != "when"}, "ceiling": mine["ceiling"],
                                    "areas": sorted({own, *(a for a in main["areas"] if a.startswith("merges-"))})})
            self.assertGreater(mine["ceiling"], 0)


class Tiers(unittest.TestCase):
    """A change waits for the quick checks alone (checks/README.md, "Which checks a change runs")."""

    @classmethod
    def setUpClass(cls):
        cls.found = repo()
        cls.checks = {c["name"]: c for c in cls.found["checks"]}

    def test_the_whole_browser_suite_is_deep_and_a_change_runs_its_own_spec_files(self):
        self.assertEqual(self.checks["e2e"]["when"], "main")
        self.assertEqual(self.checks["e2e"]["run"], "bash tools/checks/e2e.sh")
        changed = self.checks["e2e.changed"]
        self.assertEqual((changed.get("when", "merge"), changed["run"]), ("merge", "bash tools/checks/e2e.sh changed"))
        self.assertEqual(changed["areas"], self.checks["e2e"]["areas"])  # any change that could touch a spec file

    def test_every_line_gates_toml_lists_as_deep_runs_in_a_run_of_every_check_only(self):
        # Unless it has `merge_paths`: then it runs before a merge for a change to those paths alone.
        import tomllib
        toml = tomllib.loads((discover.HERE / "gates.toml").read_text())
        deep, merges = toml["deep"]["lines"], {n for n, line in toml["lines"].items() if "merge_paths" in line}
        self.assertEqual(len(deep), len(set(deep)))
        self.assertEqual([n for n in deep if n not in merges and self.checks.get(n, {}).get("when") != "main"], [])
        for name in merges:
            self.assertEqual(self.checks[name].get("when", "merge"), "merge", name)
            self.assertEqual(self.checks[name]["areas"], [f"merges-{name}"], name)
            self.assertEqual(self.found["areas"][f"merges-{name}"], toml["lines"][name]["merge_paths"], name)
        self.assertEqual([p for p in self.found["problems"] if "[deep]" in p], [])

    def test_a_change_to_the_contract_runs_the_live_flows_and_one_to_embed_code_alone_doesnt(self):
        # 06.openapi.live is deep, and main was red on it twice in two days for an operation or a
        # status that a change put in api/openapi.json with no flow that reaches it.
        live = self.checks["06.openapi.live"]
        self.assertEqual((live.get("when", "merge"), live["needs"]), ("merge", ["00.build.release"]))
        self.assertGreater(live["ceiling"], 28)  # its passes beside the Rust lines took up to 28 s
        paths = discover.globs_re(self.found["areas"][live["areas"][0]])
        # Its flows write rows into the store's tables, so a change to them runs it too: main
        # was red on it once a change merged two run tables into `run_heads`.
        for path in ("api/openapi.json", "checks/06-interactive-jobs/openapi.py",
                     "checks/06-interactive-jobs/openapi.sh",
                     "crates/salsa-control/src/store/migrations/run_heads.sql",
                     "crates/salsa-control/src/store/migrations/run_heads.postgres.sql"):
            self.assertTrue(paths.match(path), path)
        for path in ("crates/salsa-edge/src/embed.rs", "crates/salsa-edge/src/api.rs", "api/mcp-tools.json",
                     "checks/06-interactive-jobs/queue.sh"):
            self.assertFalse(paths.match(path), path)

    def test_the_global_bar_stays_before_a_merge(self):
        # What tells a change it broke the build, a lint or a unit test. The two that take longer
        # than the ceiling have one of their own.
        for name in ("00.rust.fmt", "00.rust.clippy", "00.rust.test", "00.web.typecheck", "00.web.unit", "map.lint"):
            self.assertEqual(self.checks[name].get("when", "merge"), "merge", name)
        self.assertTrue(self.checks["00.rust.test"]["ceiling"] and self.checks["00.rust.clippy"]["ceiling"])

    def test_every_build_of_a_run_waits_for_the_sweep_of_target(self):
        # The checkout's target/ is swept before a run builds in it, so a job's earlier copy of the
        # workspace goes at its next check.
        sweep = self.checks["00.target.sweep"]
        self.assertTrue(sweep.get("setup"))
        self.assertEqual(sweep.get("needs", []), [])
        gate = (discover.ROOT / "checks/00-walking-skeleton/gate.sh").read_text()
        self.assertRegex(gate, r"\ncheck target\.sweep -- python3 -I \S*tools/sweep/sweep-target")
        for name in ("00.build.release", "00.tests.list", "00.rust.clippy"):
            self.assertIn("00.target.sweep", self.checks[name]["needs"], name)

    def test_perf_measures_salsa_edge_built_as_it_ships(self):
        # idle_pss depends on salsa-edge's layout: split into incremental's 256 units, as
        # build.release splits it before a merge, the idle server read ~3.5 MB more than the binary
        # that ships. perf's own step builds it in one unit, and only perf needs that step, so no
        # other change pays the edge's longer compile.
        step = self.checks["00.build.perf"]
        self.assertTrue(step["setup"])
        self.assertEqual(step["needs"], ["00.build.release"])
        self.assertIn("00.build.perf", self.checks["00.perf"]["needs"])
        others = [c["name"] for c in self.checks.values() if "00.build.perf" in c.get("needs", []) and c["name"] != "00.perf"]
        self.assertEqual(others, [])
        gate = (discover.ROOT / "checks/00-walking-skeleton/gate.sh").read_text()
        release = re.search(r"\ncheck build\.release .*", gate).group(0)
        perf = re.search(r"\ncheck build\.perf .*", gate).group(0)
        # Every crate that ships in one unit is split there, and no other.
        profile = tomllib.loads((discover.ROOT / "Cargo.toml").read_text())["profile"]["release"]["package"]
        one_unit = {name for name, p in profile.items() if p.get("codegen-units") == 1}
        self.assertIn("salsa-edge", one_unit)
        loop = re.search(r"\n  for crate in ([^;]+); do\n    release_args\+=\(--config "
                         r'"profile\.release\.package\.\$crate\.codegen-units=256"\)\n  done\n', gate)
        self.assertEqual(set(loop.group(1).split()), one_unit)
        self.assertIn('"${release_args[@]}"', release)
        self.assertNotIn("release_args", perf)
        self.assertIn('env "${release_env[@]}" cargo build --release --locked -p salsa', perf)
        self.assertLess(gate.index(release), gate.index(perf))

    def test_a_line_that_requires_rust_tests_reads_the_runs_list_and_is_never_deep(self):
        # require-rust-tests.sh reads what the setup step 00.tests.list wrote, so it takes no cargo
        # lock: a line that runs it is quick, and none has a reason to leave the checks before a merge.
        step = self.checks[discover.TESTS_LIST]
        self.assertTrue(step["setup"])
        self.assertEqual(step["run"].split()[-1], "tests.list")
        self.assertNotIn("when", step)
        ran = 0  # the lines of the gate files that run the script, counted in the files themselves
        for _, gate in discover.gate_files():
            ran += (discover.ROOT / gate).read_text().count('/require-rust-tests.sh"')
        readers = [c for c in self.checks.values() if discover.TESTS_LIST in c.get("needs", []) and c["name"] != "00.rust.test"]
        self.assertGreaterEqual(ran, 70)
        self.assertEqual(len(readers), ran)
        for c in readers:
            self.assertTrue(c["name"].endswith(("tests.required", "tests-required")), c["name"])
            self.assertEqual(c.get("when", "merge"), "merge", c["name"])
            self.assertEqual(c["needs"], [discover.TESTS_LIST], c["name"])  # and no release build
        # The tests run from the binaries that step built, and still need this run's release build.
        self.assertEqual(self.checks["00.rust.test"]["needs"], ["00.build.release", discover.TESTS_LIST])
        # No other line builds the tests: a black-box check by name starts no test build.
        self.assertEqual(self.checks["27.rdp.probe"]["needs"], ["00.build.release"])

    def test_a_line_that_requires_web_tests_reads_the_runs_report_and_is_never_deep(self):
        # require-web-tests.sh reads the report the setup step 00.web.unit.junit wrote, so the web
        # unit tests run once a run: 00.web.unit and each web.unit-required line run none.
        step = self.checks[discover.WEB_UNIT]
        self.assertTrue(step["setup"])
        self.assertEqual(step["run"].split()[-1], "web.unit.junit")
        self.assertEqual(step["needs"], ["00.web.build"])  # its suites load the WASM codecs web.build makes
        self.assertNotIn("when", step)
        ran = 0  # the lines of the gate files that run a reader, counted in the files themselves
        for _, gate in discover.gate_files():
            text = (discover.ROOT / gate).read_text()
            ran += text.count('/web-unit-required.sh"') + text.count('/require-web-tests.sh"')
        readers = [c for c in self.checks.values() if discover.WEB_UNIT in c.get("needs", [])]
        self.assertGreaterEqual(ran, 29)  # 00.web.unit and the 28 gates' lines
        self.assertEqual(len(readers), ran)
        for c in readers:
            self.assertTrue(c["name"] == "00.web.unit" or c["name"].endswith(("web.unit-required", "web.unit.required")), c["name"])
            self.assertEqual(c.get("when", "merge"), "merge", c["name"])
            self.assertEqual(c["needs"], [discover.WEB_UNIT], c["name"])  # and no release build
        # No other line runs the web unit tests: each gate's script is its list, read from the report.
        for path in discover.ROOT.glob("checks/[0-9][0-9]-*/web-unit-required.sh"):
            code = [line for line in path.read_text().splitlines() if not line.startswith("#")]
            self.assertNotIn("node", " ".join(code), path)

    def test_a_deep_name_that_is_no_checks_is_a_problem(self):
        problems = edited(lambda t: t["deep"]["lines"].append("45.rungs.dorps"))["problems"]
        self.assertTrue(any("`[deep]` lists `45.rungs.dorps`, which is no check's name" in p for p in problems), problems)


def edited(edit) -> dict:
    """What discover.py finds with gates.toml edited (`edit` changes the parsed file in place)."""
    return on_the_repo(edit)


class GatesToml(unittest.TestCase):
    """gates.toml is no longer `core`: a change to it runs map.lint and these tests, not every
    check. So what an edit to it can get wrong is refused by map.lint, and what it sets is what
    the runner is given."""

    @classmethod
    def setUpClass(cls):
        import tomllib
        cls.text = (discover.HERE / "gates.toml").read_text()
        cls.loads = staticmethod(tomllib.loads)
        cls.numbered = {gid for gid, gate in discover.gate_files() if discover.numbered(gate)}
        cls.lines = {c["name"] for c in repo()["checks"] if "group" in c}  # the gates' lines: not e2e, the lint, a step

    def problems(self, edit) -> list[str]:
        """What map.lint says of gates.toml's settings, with the file edited."""
        table = self.loads(self.text)
        edit(table)
        return discover.settings_problems(table, self.numbered, self.lines)

    def assertProblem(self, edit, text: str):
        problems = self.problems(edit)
        self.assertEqual(len(problems), 1, problems)  # the edit's one problem
        self.assertIn(text, problems[0])
        self.assertIn("tools/checks/gates.toml: ", problems[0])

    def test_the_file_as_it_is_has_no_problem(self):
        self.assertEqual(repo()["problems"], [])
        self.assertEqual(self.problems(lambda t: None), [])
        self.assertIn("27.rdp.probe", self.lines)
        self.assertFalse({"e2e", "e2e.changed", "map.lint", "00.build.release"} & self.lines)

    def test_a_line_sets_its_ceiling_and_serial(self):
        def edit(t):
            t["lines"]["27.rdp.probe"] = {"ceiling": 45, "serial": True}
            t["lines"]["scratch.discover"]["ceiling"] = 20.5

        found = edited(edit)
        checks, before = {c["name"]: c for c in found["checks"]}, {c["name"]: c for c in repo()["checks"]}
        self.assertEqual(found["problems"], [])
        # Both are in the listing, and nothing else of the line changed: it runs before a merge still.
        self.assertEqual(checks["27.rdp.probe"], {**before["27.rdp.probe"], "ceiling": 45, "serial": True})
        self.assertEqual(checks["27.rdp.probe"].get("when", "merge"), "merge")
        self.assertEqual(checks["scratch.discover"], {**before["scratch.discover"], "ceiling": 20.5})  # a gate's under checks/ too
        self.assertEqual([c for c in found["checks"] if c["name"] not in ("27.rdp.probe", "scratch.discover")],
                         [c for c in repo()["checks"] if c["name"] not in ("27.rdp.probe", "scratch.discover")])

    def test_no_line_has_either_unless_gates_toml_or_gate_00_says_so(self):
        mine = self.loads(self.text)["lines"]
        for c in repo()["checks"]:
            if c["name"].startswith("00.") or c["name"] in ("e2e", "e2e.changed"):
                continue
            self.assertEqual(c.get("ceiling"), mine.get(c["name"], {}).get("ceiling"), c["name"])
            if c.get("when") != "main":  # a measure is serial by its kind
                self.assertEqual(c.get("serial"), mine.get(c["name"], {}).get("serial"), c["name"])

    def test_a_line_that_is_no_checks_is_a_problem(self):
        self.assertProblem(lambda t: t["lines"].update({"27.rdp.prob": {"ceiling": 30}}),
                           "`[lines]` has `27.rdp.prob`, which is no gate's line")
        # Not a gate's line: the suite, the lint and gate 00's are listed in discover.py.
        self.assertProblem(lambda t: t["lines"].update({"e2e.changed": {"ceiling": 30}}), "which is no gate's line")
        self.assertProblem(lambda t: t["lines"].update({"00.rust.test": {"ceiling": 300}}),
                           "gate 00's lines are set in discover.py")

    def test_a_setting_that_is_none_is_a_problem(self):
        self.assertProblem(lambda t: t["lines"]["scratch.discover"].update(ceilling=30),
                           '`[lines."scratch.discover"]` sets `ceilling`, which is no setting')

    def test_a_value_that_is_not_one_is_a_problem(self):
        for key, value, what in (("ceiling", "30", "seconds"), ("ceiling", 0, "seconds"), ("ceiling", True, "seconds"),
                                 ("serial", "yes", "true or false"), ("serial", 1, "true or false"),
                                 ("build", "false", "true or false"), ("areas", "docs", "a list of areas"),
                                 ("areas", [], "a list of areas"), ("reads", 3, "a command"),
                                 ("needs", "51.fuzz.build", "a list of lines of its gate, above it"),
                                 ("needs", [], "a list of lines of its gate, above it"),
                                 ("merge_paths", "api/openapi.json", "a list of path globs"),
                                 ("merge_paths", [], "a list of path globs"), ("merge_paths", [""], "a list of path globs")):
            with self.subTest(key=key, value=value):
                self.assertProblem(lambda t: t["lines"]["scratch.discover"].update({key: value}),
                                   f'`[lines."scratch.discover"]` sets `{key}` to {value!r}: it is {what}')

    def test_a_line_that_others_need_is_a_step(self):
        # The fuzz binaries: 51.fuzz.build makes them, and the smoke and its measure run them. A run
        # runs a step first wherever a check that needs it is to run, so `just gate --only
        # 51.fuzz.smoke` builds them (it failed with `no binary` in a checkout that had none).
        checks = {c["name"]: c for c in repo()["checks"]}
        build = checks["51.fuzz.build"]
        self.assertIs(build.get("setup"), True)
        self.assertNotIn("when", build)  # no tier of its own: it runs where a line that needs it does
        self.assertNotIn("needs", build)  # cargo fuzz in target/fuzz, and no release binary
        for name in ("51.fuzz.smoke", "51.fuzz.rate"):
            self.assertEqual(checks[name]["needs"], ["51.fuzz.build"], name)
            self.assertEqual(checks[name]["when"], "main", name)
            self.assertNotIn("setup", checks[name], name)
        self.assertNotIn("setup", checks["51.fuzz.check"])  # the build's quick part is a change's check still
        self.assertEqual(checks["51.fuzz.check"].get("when", "merge"), "merge")
        self.assertIn("51.fuzz.build", self.lines)  # a gate's line still: its settings are gates.toml's
        # Gate 36's is the other: the build with Salsa's own H.264 (a cargo feature the build that
        # ships doesn't have), which its deep lines and the whole e2e suite's `video` server run.
        h264 = checks["36.build.h264"]
        self.assertIs(h264.get("setup"), True)
        self.assertNotIn("when", h264)
        self.assertEqual(h264["needs"], ["00.web.build"])  # salsa-web embeds web/dist
        for name in ("36.probe.h264", "36.pt.h264", "36.rust.h264", "36.pt_h264"):
            self.assertIn("36.build.h264", checks[name]["needs"], name)
            self.assertEqual(checks[name]["when"], "main", name)  # deep: no change waits for a second build
        self.assertIn("36.build.h264", checks["e2e"]["needs"])
        self.assertNotIn("36.build.h264", checks["e2e.changed"]["needs"])  # e2e.sh builds it when a test needs it
        # No other line is a step, and no need is listed that isn't one.
        steps = {c["name"] for c in repo()["checks"] if c.get("setup")}
        self.assertEqual({n for n in steps if not n.startswith("00.")}, {"36.build.h264", "51.fuzz.build"})
        self.assertEqual([(c["name"], n) for c in repo()["checks"] for n in c.get("needs", []) if n not in steps], [])

    def test_a_need_adds_to_what_the_line_needs(self):
        # A line that runs a release binary and a step's output needs both.
        found = edited(lambda t: t["lines"]["51.fuzz.smoke"].pop("build"))
        checks = {c["name"]: c for c in found["checks"]}
        self.assertEqual(found["problems"], [])
        self.assertEqual(checks["51.fuzz.smoke"]["needs"], ["00.build.release", "51.fuzz.build"])

    def test_a_line_that_needs_a_gate_00_step_of_the_checkout_needs_it_and_no_build(self):
        # A text check that runs tsc or Playwright from node_modules (52.api.reports, which reads
        # the codecs too, and old-page.tests.listed): `tools/checks/line --plan` runs it when the
        # checkout's output of the step is current, and a change builds no release binary for it.
        for need in discover.CHECKOUT_STEPS:
            with self.subTest(need=need):
                found = edited(lambda t, need=need: t["lines"].setdefault("27.rdp.probe", {}).update(needs=[need]))
                checks = {c["name"]: c for c in found["checks"]}
                self.assertEqual(found["problems"], [])
                self.assertEqual(checks["27.rdp.probe"]["needs"], [need])
        # `build = true` beside it keeps the release build.
        found = edited(lambda t: t["lines"].setdefault("27.rdp.probe", {}).update(needs=["00.web.install"], build=True))
        checks = {c["name"]: c for c in found["checks"]}
        self.assertEqual(checks["27.rdp.probe"]["needs"], ["00.build.release", "00.web.install"])

    def test_a_need_that_is_no_check_line_of_its_gate_above_is_a_problem(self):
        for need in ("51.fuzz.biuld",  # no line
                     "51.fuzz.smoke",  # itself
                     "51.tls.dev-cert",  # a line below it
                     "51.fuzz.rate",  # a measure
                     "27.rdp.probe"):  # another gate's
            with self.subTest(need=need):
                problems = edited(lambda t: t["lines"]["51.fuzz.smoke"].update(needs=[need]))["problems"]
                said = f"tools/checks/gates.toml: `51.fuzz.smoke` needs `{need}`, which is no `check` line of its gate above it"
                self.assertEqual(len([p for p in problems if said in p]), 1, problems)
                # Nothing else, but that a line of `[deep]` (the smoke is one) would be a step.
                self.assertEqual([p for p in problems if said not in p and f"`[deep]` lists `{need}`" not in p], [])

    def test_a_step_listed_as_deep_is_a_problem(self):
        problems = edited(lambda t: t["deep"]["lines"].append("51.fuzz.build"))["problems"]
        self.assertEqual(len(problems), 1, problems)
        self.assertIn("tools/checks/gates.toml: `[deep]` lists `51.fuzz.build`, which other lines need", problems[0])

    def test_merge_paths_are_for_a_deep_line_with_a_ceiling_and_name_files(self):
        def one(edit, text):
            problems = edited(edit)["problems"]
            self.assertEqual(len(problems), 1, problems)
            self.assertIn("tools/checks/gates.toml: ", problems[0])
            self.assertIn(text, problems[0])

        # Not deep: a change runs it for its areas already.
        one(lambda t: t["lines"]["scratch.discover"].update(merge_paths=["tools/checks/discover.py"], ceiling=20),
            "`scratch.discover` sets `merge_paths`, and isn't in `[deep]`")
        # A measure (and a check after one) runs alone in a run of every check: never before a merge.
        one(lambda t: t["lines"].update({"51.fuzz.rate": {"build": False, "needs": ["51.fuzz.build"],
                                                          "merge_paths": ["fuzz/**"]}}),
            "`51.fuzz.rate` sets `merge_paths`, and runs in a run of every check only")
        # Deep for its time, so a change that runs it needs a ceiling of its own.
        one(lambda t: t["lines"]["06.openapi.live"].pop("ceiling"), "`06.openapi.live` sets `merge_paths` and no `ceiling`")
        # A glob that matches nothing (a renamed contract) would never run it.
        one(lambda t: t["lines"]["06.openapi.live"]["merge_paths"].append("api/openapi.yaml"),
            "`06.openapi.live`'s `merge_paths` has `api/openapi.yaml`, which matches no file")
        # Out of `[deep]`, the setting is refused, and the line is a change's for its gate's areas.
        found = edited(lambda t: t["deep"]["lines"].remove("06.openapi.live"))
        self.assertEqual(len(found["problems"]), 1, found["problems"])
        self.assertIn("isn't in `[deep]`", found["problems"][0])
        live = {c["name"]: c for c in found["checks"]}["06.openapi.live"]
        self.assertIn("embed", live["areas"])
        self.assertNotIn("merges-06.openapi.live", found["areas"])

    def test_a_deep_line_with_merge_paths_is_deep_again_without_them(self):
        found = edited(lambda t: t["lines"].pop("06.openapi.live"))
        self.assertEqual(found["problems"], [])
        self.assertEqual({c["name"]: c for c in found["checks"]}["06.openapi.live"]["when"], "main")
        # Its own area is gone (another line's `merge_paths` keeps that line's).
        self.assertNotIn("merges-06.openapi.live", found["areas"])
        self.assertIn("merges-sandbox.resolver-replaced", found["areas"])

    def test_a_gate_whose_areas_are_none_is_a_problem(self):
        self.assertProblem(lambda t: t["gates"].update({"45": []}), "`[gates]` gives `45` no areas: []")
        self.assertProblem(lambda t: t["gates"].update({"45": "desktop"}), "`[gates]` gives `45` no areas: 'desktop'")

    def test_a_gate_that_is_no_numbered_gates_is_a_problem(self):
        for gid in ("99", "app", "00"):
            with self.subTest(gate=gid):
                self.assertProblem(lambda t: t["gates"].update({gid: ["desktop"]}),
                                   f"`[gates]` lists `{gid}`, which is no numbered gate's file")

    def test_what_the_whole_listing_sees_is_a_problem_too(self):
        # A gate left out, a `[deep]` name that is no check's, a ceiling on a check that only
        # a run of every check runs: one listing, each named once, and nothing else.
        def edit(t):
            t["gates"].pop("45")
            t["deep"]["lines"].append("45.rungs.dorps")
            t["lines"]["43.settle.corpus"] = {"ceiling": 200}  # a line of `[deep]`
            t["lines"]["bad.reads"] = {"reads": 7}  # not run: refused as a value

        problems = edited(edit)["problems"]
        for text in ("checks/45-v-watch-rungs-watchers-stills/gate.sh: no areas in tools/checks/gates.toml",
                     "`[deep]` lists `45.rungs.dorps`, which is no check's name",
                     "`43.settle.corpus` has a `ceiling` and runs in a run of every check only",
                     "`[lines]` has `bad.reads`, which is no gate's line",
                     '`[lines."bad.reads"]` sets `reads` to 7: it is a command'):
            self.assertEqual(len([p for p in problems if text in p]), 1, (text, problems))
        self.assertEqual(len(problems), 5, problems)


class Readers(unittest.TestCase):
    """map.lint on a scratch tree with one gate, `checks/embed/gate.sh`, listed through the real
    gatelib.sh: a line that reads the tests' list or report and isn't named or placed for it is a
    problem there, so the change that adds the line is told (every change runs the lint; the tests
    of Tiers, above, run for a change to the map only)."""

    RUST = 'bash "$C0/require-rust-tests.sh" a_test'
    WEB = 'bash "$C0/require-web-tests.sh" "x.test.ts: a test"'

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.real = (discover.ROOT, discover.HERE, discover.tracked)
        self.gatelib = discover.ROOT / "tools/checks/gatelib.sh"
        discover.ROOT, discover.HERE, discover.tracked = self.root, self.root / "tools/checks", lambda *paths: []
        write(self.root, "tools/checks/areas.toml", "".join(f"[areas.{a}]\npaths = []\n" for a in ("core", "shared", "e2e-all"))
              + '[areas.embed]\npaths = ["checks/embed/**"]\n')

    def tearDown(self):
        discover.ROOT, discover.HERE, discover.tracked = self.real
        self.tmp.cleanup()

    def lint(self, *gate: str, deep: tuple[str, ...] = ()) -> list[str]:
        """What map.lint says of the scratch tree whose gate has these lines."""
        write(self.root, "tools/checks/gates.toml", f"[gates]\n[deep]\nlines = {list(deep)!r}\n")
        write(self.root, "checks/embed/gate.sh", "\n".join([
            f'source "{self.gatelib}"', 'C0="$REPO_ROOT/checks/00-walking-skeleton"', *gate, ""]))
        found = discover.discover(lint=True)
        self.assertEqual([c["name"] for c in found["checks"] if "group" in c],
                         [f"embed.{line.split()[1]}" for line in gate if line.split()[0] in ("check", "measure")])
        return found["problems"]

    def assertProblem(self, problems: list[str], *texts: str):
        self.assertEqual(len(problems), 1, problems)
        for text in texts:
            self.assertIn(text, problems[0])

    def test_lines_named_for_what_they_read_are_no_problem(self):
        self.assertEqual(self.lint(f"check kit.tests-required -- {self.RUST}", f"check kit.tests.required -- {self.RUST}",
                                   f"check kit.lease-tests-required -- {self.RUST}",
                                   f"check kit.web.unit-required -- {self.WEB}", f"check kit.web.unit.required -- {self.WEB}",
                                   'check kit.old.web.unit-required -- bash "$C0/web-unit-required.sh"',
                                   'check kit.walk --timeout 60 -- bash "$C0/walk.sh"',
                                   'measure kit.speed -- bash "$C0/speed.sh"', 'check kit.after -- bash "$C0/after.sh"'), [])

    def test_a_line_that_requires_rust_tests_under_another_name_is_a_problem(self):
        self.assertProblem(self.lint(f"check x.rust-needed -- {self.RUST}"),
                           "checks/embed/gate.sh: `embed.x.rust-needed` runs require-rust-tests.sh",
                           "rename the line `x.rust-needed` to `x.tests-required`")
        self.assertProblem(self.lint(f"check headless.lease-required -- {self.RUST}", f"check headless.tests-required -- {self.RUST}"),
                           "`embed.headless.lease-required` runs require-rust-tests.sh",
                           "to `headless.lease-required.tests-required`")  # `headless.tests-required` is another line's
        self.assertProblem(self.lint(f"check needed -- {self.RUST}"), "rename the line `needed` to `tests-required`")

    def test_a_line_that_requires_web_tests_under_another_name_is_a_problem(self):
        # Named as a line that reads the Rust tests' list is: it reads the web tests' report.
        self.assertProblem(self.lint(f"check headless.tests-required -- {self.WEB}"),
                           "checks/embed/gate.sh: `embed.headless.tests-required` runs require-web-tests.sh",
                           "to end `web.unit-required` (or `web.unit.required`)",
                           "rename the line `headless.tests-required` to `headless.web.unit-required`")
        self.assertProblem(self.lint('check old.web-unit -- bash "$C0/web-unit-required.sh"'),
                           "rename the line `old.web-unit` to `old.web.unit-required`")

    def test_a_line_that_reads_both_is_a_problem(self):
        self.assertProblem(self.lint(f'check kit.tests-required -- {self.RUST} "$C0/require-web-tests.sh"'),
                           "`embed.kit.tests-required` runs require-rust-tests.sh and require-web-tests.sh both",
                           "one that ends `tests-required` and one that ends `web.unit-required`")

    def test_one_only_a_run_of_every_check_would_run_is_a_problem(self):
        self.assertProblem(self.lint('measure kit.speed -- bash "$C0/speed.sh"', f"check kit.tests-required -- {self.RUST}"),
                           "checks/embed/gate.sh: `embed.kit.tests-required` follows a measure in its gate",
                           "reads the list of the Rust tests", "above the gate's first measure")
        self.assertProblem(self.lint(f"check kit.web.unit-required -- {self.WEB}", deep=("embed.kit.web.unit-required",)),
                           "tools/checks/gates.toml: `[deep]` lists `embed.kit.web.unit-required`",
                           "reads the web unit tests' report")

    def test_one_that_gatelib_cannot_see_is_a_problem(self):
        # Inside a `bash -c` the line gets no step, and reads a list that only another check's need made.
        self.assertProblem(self.lint(f"check kit.tests-required -- bash -c '{self.RUST} && true'"),
                           'checks/embed/gate.sh: has `/require-rust-tests.sh"` 1 times, and 0 of its lines run it',
                           "not inside a `bash -c`")
        self.assertProblem(self.lint(f"check kit.web.unit-required -- {self.WEB}", f"check kit.more -- bash -c '{self.WEB}'"),
                           'has `/require-web-tests.sh"` 2 times, and 1 of its lines run it')
        self.assertProblem(self.lint(f'check kit.tests-required -- {self.RUST} "$C0/require-rust-tests.sh"'),
                           'has `/require-rust-tests.sh"` 2 times, and 1 of its lines run it', "once a line")

    def test_the_lint_itself_fails_by_the_lines_name(self):
        # As `map.lint` runs it: `discover.py --lint` prints the problem and exits 1.
        import contextlib
        import io
        self.lint(f"check x.rust-needed -- {self.RUST}")  # leaves the scratch tree so
        argv, out = sys.argv, io.StringIO()
        sys.argv = ["discover.py", "--lint"]
        try:
            with contextlib.redirect_stdout(out):
                code = discover.main()
        finally:
            sys.argv = argv
        self.assertEqual(code, 1)
        self.assertIn("`embed.x.rust-needed` runs require-rust-tests.sh", out.getvalue())
        self.assertEqual(len(out.getvalue().splitlines()), 1)


class FirstRuns(unittest.TestCase):
    """A deep line or a measure runs before the merge of the change that adds it, or edits its
    command, and in a run of every check only from then on (three of six checks that were red on
    main at once had never passed anywhere). On a scratch repository with one gate,
    `checks/embed/gate.sh`, listed through the real gatelib.sh: its `main` is main, and what the
    tests edit is the change, uncommitted or on a branch."""

    GATE = "checks/embed/gate.sh"
    LINES = ('C="$GATE_DIR"', "PG=--postgres",
             "check quick -- true",
             "# A slow one.",
             'check slow --timeout 60 -- bash "$C/slow.sh"',
             'check twin.postgres -- bash "$C/slow.sh" $PG',
             'measure speed --timeout 30 -- bash "$C/speed.sh" --measure',
             "metric speed speed_ms .ms le 5 ms",
             "check after -- true")
    DEEP = ("embed.slow", "embed.twin.postgres")
    MAIN = {"embed.slow", "embed.twin.postgres", "embed.speed", "embed.after"}  # what only a run of every check runs of it

    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        cls.root = Path(cls.tmp.name) / "repo"
        cls.root.mkdir()
        cls.gatelib = discover.ROOT / "tools/checks/gatelib.sh"
        cls.real = (discover.ROOT, discover.HERE)
        discover.ROOT, discover.HERE = cls.root, cls.root / "tools/checks"
        cls.git("init", "-q", "-b", "main")
        write(cls.root, "tools/checks/areas.toml", '[areas.core]\npaths = ["tools/checks/**"]\n'
              + "".join(f"[areas.{a}]\npaths = []\n" for a in ("shared", "e2e-all"))
              + '[areas.embed]\npaths = ["crates/embed/**"]\n')
        write(cls.root, "README.md", "a scratch repository\n")
        cls.gate(*cls.LINES)
        cls.git("add", "-A")
        cls.git("commit", "-q", "-m", "main")
        cls.git("tag", "start")

    @classmethod
    def tearDownClass(cls):
        discover.ROOT, discover.HERE = cls.real
        cls.tmp.cleanup()

    def setUp(self):  # main as it began, with nothing of the last test's change or branches
        self.git("checkout", "-q", "-f", "-B", "main", "start")
        self.git("clean", "-q", "-fd")
        for ref in self.git("for-each-ref", "--format=%(refname)", "refs/heads", "refs/remotes").split():
            if ref != "refs/heads/main":
                self.git("update-ref", "-d", ref)

    @classmethod
    def git(cls, *args: str) -> str:
        return subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false",
                               *args], cwd=cls.root, check=True, capture_output=True, text=True).stdout.strip()

    @classmethod
    def gate(cls, *lines: str, deep: tuple[str, ...] = DEEP, settings: str = "", path: str = GATE) -> None:
        write(cls.root, "tools/checks/gates.toml", f"[gates]\n[deep]\nlines = {list(deep)!r}\n{settings}")
        write(cls.root, path, "\n".join([f'source "{cls.gatelib}"', *lines, ""]))

    def found(self) -> dict[str, dict]:
        found = discover.discover(lint=True)
        self.assertEqual(found["problems"], [])
        self.areas = found["areas"]
        return {c["name"]: c for c in found["checks"] if "group" in c}

    def main_only(self) -> set[str]:
        return {name for name, c in self.found().items() if c.get("when") == "main"}

    def assertMergesWith(self, check: dict, path: str):
        """It runs before the merge of a change to `path`: a check of the change, in an area
        that claims the path. And as a run of every check runs it: the same command, alone if it was."""
        self.assertEqual(check.get("when", "merge"), "merge", check)
        self.assertTrue(any(discover.glob_re(g).match(path) for a in check["areas"] for g in self.areas[a]), check)
        self.assertGreater(check["ceiling"], 0)  # its own, not the 10 s of a check before a merge

    def run_line(self, check: dict) -> tuple[int, str]:
        """The check's command as `just gate` runs it (gate-line.sh, from the real checkout), on the
        scratch repository: how it ended, and what it printed."""
        run = Path(self.tmp.name) / "run" / check["name"]
        scratch = Path(self.tmp.name) / "scratch" / check["name"]
        scratch.mkdir(parents=True)
        proc = subprocess.run(shlex.split(check["run"]), cwd=self.real[0], capture_output=True, text=True, stdin=subprocess.DEVNULL,
                              env=dict(os.environ, GATE_ROOT=str(self.root), GATE_RUN_DIR=str(run), GATE_RUN_LOGS=str(run / "logs"),
                                       TMPDIR=str(scratch)))
        return proc.returncode, proc.stdout + proc.stderr

    def test_on_main_and_for_a_change_that_adds_none_nothing_more_runs(self):
        before = discover.discover()
        self.assertEqual({c["name"] for c in before["checks"] if c.get("when") == "main"} - {"e2e"}, self.MAIN)
        self.assertEqual(before["checks"][0], {"name": "embed.quick", "run": f"bash tools/checks/gate-line.sh {self.GATE} quick",
                                               "timeout": 960, "group": "gate-embed", "areas": ["embed", "gate-embed"],
                                               "needs": ["00.build.release"]})
        # A change elsewhere, uncommitted and then on a branch: the listing is main's.
        write(self.root, "README.md", "edited\n")
        write(self.root, "crates/embed/src/lib.rs", "// new\n")
        self.assertEqual(discover.discover(), before)
        self.git("checkout", "-q", "-b", "change/elsewhere")
        self.git("add", "-A")
        self.git("commit", "-q", "-m", "elsewhere")
        self.assertEqual(discover.discover(), before)
        self.assertEqual(discover.first_runs([self.GATE]), {})  # no gate file differs: none is listed again

    def test_a_branch_that_adds_a_deep_line_or_a_measure_whose_command_fails_cannot_pass(self):
        # Three that had never passed, as they were written: a `.postgres` line that fails, and a measure
        # whose stdout isn't one JSON object. And two that pass, beside them.
        self.git("checkout", "-q", "-b", "change/adds")
        self.gate(*self.LINES[:5],  # above the measure: a deep line is a `check` before its gate's first
                  'check drain.postgres --timeout 20 -- bash -c "echo no such option: --postgres >&2; exit 2"',
                  "check drain.sqlite --timeout 20 -- true",
                  *self.LINES[5:],
                  "measure audit.writers --timeout 20 -- bash -c 'echo ok: three writers; echo {}'",
                  "metric audit.writers per_s .entries_per_s ge 1000 entries/s",
                  """measure audit.readers --timeout 20 -- bash -c 'echo ok: three readers >&2; echo "{\\"per_s\\": 2000}"'""",
                  "metric audit.readers per_s .per_s ge 1000 entries/s",
                  deep=(*self.DEEP, "embed.drain.postgres", "embed.drain.sqlite"))
        added = {"embed.drain.postgres", "embed.drain.sqlite", "embed.audit.writers", "embed.audit.readers"}
        for committed in (False, True):  # a run of the working tree, and one of the commit that will merge
            if committed:
                self.git("add", "-A")
                self.git("commit", "-q", "-m", "a deep line and a measure")
            found = self.found()
            self.assertEqual({n for n, c in found.items() if c.get("when") == "main"}, self.MAIN)  # those stay a run of every check's
            for name in added:
                self.assertMergesWith(found[name], self.GATE)
                self.assertEqual(found[name]["areas"], ["gate-embed"])  # its own scripts alone: one run, which then stands
            for name in ("embed.audit.writers", "embed.audit.readers"):  # with the machine to itself, as in a run of every check
                self.assertEqual((found[name]["alone"], found[name]["serial"], found[name]["run"].split()[-1]),
                                 (True, True, "disk"), name)
            self.assertNotIn("alone", found["embed.drain.postgres"])
            self.assertEqual(found["embed.drain.postgres"]["ceiling"], 20)  # its own limit
        code, said = self.run_line(found["embed.drain.postgres"])
        self.assertNotEqual(code, 0, said)
        self.assertIn("no such option: --postgres", said)
        code, said = self.run_line(found["embed.audit.writers"])
        self.assertNotEqual(code, 0, said)
        self.assertIn("stdout is not a single JSON object", said)
        for name in ("embed.drain.sqlite", "embed.audit.readers"):  # and the line that is right passes there
            code, said = self.run_line(found[name])
            self.assertEqual(code, 0, said)
        # Merged, they run in a run of every check only: as every other deep line and measure.
        self.git("branch", "-q", "-f", "main", "HEAD")
        self.assertEqual(self.main_only(), self.MAIN | added)

    def test_an_edit_of_a_lines_command_is_a_first_run_and_one_of_its_comment_or_timeout_is_not(self):
        lines = list(self.LINES)

        def edited(n: int, text: str) -> set[str]:
            """The main-only lines that are the change's once line `n` of the gate is `text`."""
            self.gate(*lines[:n], text, *lines[n + 1:])
            return self.MAIN - self.main_only()

        self.assertEqual(edited(3, "# A slow one, said otherwise."), set())
        self.assertEqual(edited(4, 'check slow --timeout 90 -- bash "$C/slow.sh"'), set())
        self.assertEqual(edited(4, 'check slow --timeout 60 -- bash   "$C/slow.sh"'), set())  # as bash is given it
        self.assertEqual(edited(4, 'check slow --timeout 60 -- bash "$C/slow.sh" --all'), {"embed.slow"})
        # A variable of the gate that a line's command has: the line it reaches, and no other.
        self.assertEqual(edited(1, 'PG="--postgres --fast"'), {"embed.twin.postgres"})
        # A measure's metric is the measure's: a limit, or one more.
        self.assertEqual(edited(7, "metric speed speed_ms .ms le 4 ms"), {"embed.speed"})
        self.assertEqual(edited(7, "metric speed speed_ms .ms le 5 ms\nmetric speed speed_p99 .p99 le 9 ms"), {"embed.speed"})
        # A check made a measure has to print JSON now: new, though its command is the same. What
        # follows it in the gate runs alone now (it may read what was measured), and nothing new.
        self.gate(*lines[:4], lines[4].replace("check slow", "measure slow"), *lines[5:], deep=("embed.twin.postgres",))
        found = self.found()
        self.assertMergesWith(found["embed.slow"], self.GATE)
        self.assertTrue(found["embed.slow"]["alone"])
        self.assertEqual({n for n, c in found.items() if c.get("when") == "main"}, self.MAIN - {"embed.slow"})
        # A quick check the change adds or edits is the change's as it always was: in its gate's areas.
        self.gate(*lines[:2], "check quick -- true --more", "check quicker -- true", *lines[3:])
        found = self.found()
        for name in ("embed.quick", "embed.quicker"):
            self.assertEqual((found[name]["areas"], "ceiling" in found[name]), (["embed", "gate-embed"], False))
        self.assertEqual({n for n, c in found.items() if c.get("when") == "main"}, self.MAIN)

    def test_a_new_gate_files_main_only_lines_are_all_first_runs(self):
        write(self.root, "tools/checks/areas.toml", (self.root / "tools/checks/areas.toml").read_text() + "[areas.more]\npaths = []\n")
        self.gate("check quick -- true", "measure speed -- true", "check after -- true", path="checks/more/gate.sh")
        found = self.found()  # untracked: a run before the change's first commit
        self.assertEqual({n for n, c in found.items() if c.get("when") == "main"}, self.MAIN)
        for name in ("more.speed", "more.after"):
            self.assertMergesWith(found[name], "checks/more/gate.sh")
            self.assertEqual(found[name]["areas"], ["gate-more"])
        self.assertEqual(found["more.quick"]["areas"], ["gate-more", "more"])
        # Gate 00 has no area of its own: its file is `core`'s, which a measure added there runs for.
        self.gate("check devshell -- true", "measure perf -- true", path="checks/00-walking-skeleton/gate.sh")
        zero = {c["name"]: c for c in discover.discover()["checks"] if c["name"].startswith("00.")}
        self.assertEqual((zero["00.perf"].get("when", "merge"), zero["00.perf"]["areas"], zero["00.perf"]["alone"]),
                         ("merge", ["core"], True))
        self.assertEqual(zero["00.devshell"]["areas"], ["*"])

    def test_a_deep_line_with_merge_paths_keeps_them_and_its_ceiling(self):
        settings = '[lines."embed.slow"]\nmerge_paths = ["checks/embed/slow.sh"]\nceiling = 30\n'
        write(self.root, "checks/embed/slow.sh", "true\n")
        self.gate(*self.LINES, settings=settings)
        found = self.found()
        self.assertEqual((found["embed.slow"]["areas"], found["embed.slow"]["ceiling"]), (["merges-embed.slow"], 30))
        self.gate(*self.LINES[:4], 'check slow --timeout 60 -- bash "$C/slow.sh" --all', *self.LINES[5:], settings=settings)
        found = self.found()
        self.assertMergesWith(found["embed.slow"], self.GATE)  # the gate file isn't among its paths: its edit runs it all the same
        self.assertEqual((found["embed.slow"]["areas"], found["embed.slow"]["ceiling"]), (["gate-embed", "merges-embed.slow"], 30))

    def test_the_change_is_what_differs_from_where_the_checkout_left_main(self):
        edit = [*self.LINES[:4], 'check slow --timeout 60 -- bash "$C/slow.sh" --all', *self.LINES[5:]]
        # Main moved on after the branch began, in the same gate: its new lines aren't the branch's.
        self.git("checkout", "-q", "-b", "change/behind")
        self.git("checkout", "-q", "-b", "ahead", "main")
        self.gate(*self.LINES, "measure late -- true")
        self.git("commit", "-q", "-am", "main moves")
        self.git("update-ref", "refs/remotes/origin/main", "ahead")  # origin/main is main when there is one
        self.git("checkout", "-q", "change/behind")
        self.assertEqual(discover.base(), self.git("rev-parse", "main"))
        self.gate(*edit)
        self.assertEqual(self.MAIN - self.main_only(), {"embed.slow"})
        # With main merged in, as what will merge has it: the branch's edit, and not main's line.
        self.git("commit", "-q", "-am", "an edit")
        self.git("merge", "-q", "--no-edit", "ahead")
        self.assertEqual(discover.base(), self.git("rev-parse", "ahead"))
        self.assertEqual((self.MAIN | {"embed.late"}) - self.main_only(), {"embed.slow"})
        # No main to compare with (a tree that is no checkout of the project): as before.
        self.git("update-ref", "-d", "refs/remotes/origin/main")
        self.git("checkout", "-q", "--detach")
        self.git("branch", "-q", "-m", "main", "elsewhere")
        self.assertEqual((discover.base(), discover.first_runs([self.GATE])), ("", {}))

    def test_a_change_to_what_a_deep_lines_script_pins_runs_it_before_it_merges(self):
        # deep_pins.py's rules, through discover.py: a struct gains a field, and a deep line's
        # script compares an object of its siblings whole (34.pt.acks, 12.tickets.handoff).
        write(self.root, "checks/embed/slow.sh", "jq -e '. == {\"alpha_key\": 1, \"beta_key\": 2}' \"$1\"\n")
        struct = "pub struct Stats {\n    pub alpha_key: u8,\n    pub beta_key: u8,\n}\n"
        write(self.root, "crates/embed/src/lib.rs", struct + "pub struct Other {\n    pub one: u8,\n}\n")
        self.git("add", "-A")
        self.git("commit", "-q", "-m", "a deep line's script")
        self.git("checkout", "-q", "-b", "change/pins")
        lib = (self.root / "crates/embed/src/lib.rs").read_text()
        # A field of another struct, whose names no deep script pins: nothing more runs.
        write(self.root, "crates/embed/src/lib.rs", lib.replace("    pub one: u8,\n", "    pub one: u8,\n    pub two: u8,\n"))
        self.assertEqual(self.main_only(), self.MAIN)
        write(self.root, "crates/embed/src/lib.rs", lib.replace("    pub beta_key: u8,\n", "    pub beta_key: u8,\n    pub gamma_key: u8,\n"))
        for committed in (False, True):  # a run of the working tree, and one of the commit that will merge
            if committed:
                self.git("commit", "-q", "-am", "a field")
            found = self.found()
            # Both lines that run slow.sh; the measure and the line after it time a quiet machine, and stay.
            self.assertEqual(self.MAIN - {n for n, c in found.items() if c.get("when") == "main"},
                             {"embed.slow", "embed.twin.postgres"})
            for name, timeout in (("embed.slow", 60), ("embed.twin.postgres", 900)):
                self.assertMergesWith(found[name], "crates/embed/src/lib.rs")
                self.assertEqual(found[name]["areas"], ["gate-embed", f"pins-{name}"])  # its pass stands until those change
                self.assertEqual(self.areas[f"pins-{name}"], ["crates/embed/src/lib.rs"])
                self.assertEqual(found[name]["ceiling"], timeout)
                self.assertIn("'alpha_key', 'beta_key', beside 'gamma_key'", found[name]["why"])
        # Merged, they are deep again.
        self.git("branch", "-q", "-f", "main", "HEAD")
        self.assertEqual(self.main_only(), self.MAIN)

    def test_a_fault_in_deep_pins_fails_the_lint_and_lists_every_check(self):
        write(self.root, "crates/embed/src/lib.rs", "pub struct S {\n    pub a: u8,\n}\n")
        real = discover.deep_pins

        def broken():
            raise ImportError("deep_pins.py: a fault")
        discover.deep_pins = broken
        try:
            found = discover.discover(lint=True)
        finally:
            discover.deep_pins = real
        self.assertEqual(len(found["problems"]), 1, found["problems"])
        self.assertIn("deep_pins.py failed, so no deep line that pins the change runs", found["problems"][0])
        self.assertEqual({c["name"] for c in found["checks"] if c.get("when") == "main"} - {"e2e"}, self.MAIN)

    def test_the_gate_file_as_main_has_it_is_listed_from_its_text(self):
        # Not from the checkout's file: the same paths in both, so only an edit differs. One that
        # this gatelib.sh can't list (a file that fails) makes every line of the checkout's new.
        mine = discover.commands(self.GATE)
        self.assertEqual(mine, discover.commands(self.GATE, (self.root / self.GATE).read_text()))
        self.assertEqual(mine["speed"], ("measure", f"'bash' '{self.root}/checks/embed/speed.sh' '--measure'",
                                         ("'speed_ms' '.ms' 'le' '5' 'ms'",)))
        self.assertEqual(mine["slow"], ("check", f"'bash' '{self.root}/checks/embed/slow.sh'", ()))
        self.assertIsNone(discover.commands(self.GATE, "exit 3\n"))


class TheMap(unittest.TestCase):
    """Which areas tools/checks/'s files are in (tools/checks/areas.toml): what decides which checks run
    and how runs all of them, and a note or a setting runs what can catch a wrong one."""

    @classmethod
    def setUpClass(cls):
        import tomllib
        config = tomllib.loads((discover.ROOT / "tools/checks/areas.toml").read_text())["areas"]
        cls.config = config
        cls.areas = {name: [discover.glob_re(p) for p in spec["paths"]] for name, spec in config.items()}
        cls.checks = {c["name"]: c for c in repo()["checks"]}

    def areas_of(self, path: str) -> list[str]:
        return sorted(discover.areas_of(path, self.areas))

    def ran_by(self, path: str) -> set[str]:
        """The checks a change to this path alone runs before it merges, as `just gate` selects them."""
        mine = set(self.areas_of(path))
        if not mine or any("*" in self.config[a].get("widens", []) for a in mine):
            mine = {"*"}
        return {name for name, c in self.checks.items() if c.get("when", "merge") == "merge" and not c.get("setup")
                and ("*" in mine or "*" in c["areas"] or mine & set(c["areas"]))}

    def test_what_decides_what_runs_and_how_is_core(self):
        self.assertEqual(self.config["core"]["widens"], ["*"])
        for name in ("discover.py", "e2e.sh", "gate-line.sh"):
            self.assertIn("core", self.areas_of(f"tools/checks/{name}"), name)
        # Every file there has an area whose checks run it, and `map.lint` refuses a new one that
        # has only `tools` (every tool's).
        whole = {"tools"}
        for path in discover.tracked("tools/checks"):
            if (discover.ROOT / path).exists():
                self.assertTrue(set(self.areas_of(path)) - whole, path)
        self.assertEqual(set(self.areas_of("tools/checks/a-new-file.py")), whole)
        # Shown to the linter, never written: `map.lint` may be reading the same tree right now.
        name = "tools/checks/a-new-file.py"
        tracked, exists = discover.tracked, Path.exists
        with mock.patch.object(discover, "tracked", lambda *paths: tracked(*paths) + [name]), \
                mock.patch.object(Path, "exists", lambda path, **kw: path == discover.ROOT / name or exists(path, **kw)):
            problems = discover.discover(lint=True, pins=False)["problems"]
        self.assertEqual([p for p in problems if "a-new-file" in p],
                         ["tools/checks/a-new-file.py: in no area of tools/checks/areas.toml but `tools`: give it one "
                          "whose checks run it (`core`, if it decides which checks run and how)"])

    def test_the_readme_is_the_docs(self):
        self.assertEqual(self.areas_of("checks/README.md"), ["docs"])
        ran = self.ran_by("checks/README.md")
        # What a doc under docs/ runs.
        self.assertEqual(ran, self.ran_by("docs/development.md"))
        self.assertTrue({"docs.parity.table", "docs.ui-words", "map.lint"} <= ran, ran)
        self.assertLess(len(ran), 100)

    def test_gates_toml_runs_what_can_catch_a_wrong_edit_to_it(self):
        for path in ("tools/checks/gates.toml", "tools/checks/test_discover.py", "tools/checks/deep_pins.py",
                     "tools/checks/test_deep_pins.py"):
            # `tools`: what reads every text file of tools/ (the wall clock's readings). Not `core`:
            # a setting there runs what can catch a wrong one.
            self.assertEqual(self.areas_of(path), ["check-map", "tools"], path)
            self.assertEqual(self.ran_by(path), {"00.devshell", "00.toolchain", "map.lint", "scratch.discover",
                                                 "scratch.deep-pins", "clock.wall-clock"}, path)
        # The map these tests read is the config's too: a change to it runs them.
        self.assertIn("scratch.discover", self.ran_by("tools/checks/areas.toml"))
        self.assertNotIn("needs", self.checks["scratch.discover"])  # and they wait for no build


if __name__ == "__main__":
    unittest.main()
