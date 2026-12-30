"""tools/checks/run (`just gate`), in a repository of its own with a discover.py and an area map of
its own: which checks a change runs, and how a run runs them.

    python3 -I -m unittest discover -s tools/checks -p test_run.py    (line.run)
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

AREAS = """[checks]
jobs = 3
wrap = ["no-such-dev-shell"]

[areas.core]
widens = ["*"]
paths = ["tools/checks/**"]

[areas.app]
paths = ["app/**"]

[areas.lib]
widens = ["app"]
paths = ["lib/**"]

[areas.docs]
paths = ["docs/**"]
"""


def sh(*argv: str, cwd: Path) -> str:
    return subprocess.run(argv, cwd=cwd, check=True, capture_output=True, text=True).stdout


class RunTest(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp(prefix="test-run-"))
        self.repo = self.dir / "repo"
        self.state = self.dir / "state"
        self.out = self.dir / "ran.txt"
        (self.repo / "tools/checks").mkdir(parents=True)
        for name in ("run", "scratch.py", "turn"):
            shutil.copy2(ROOT / "tools/checks" / name, self.repo / "tools/checks" / name)
        note = f'echo "$GATE_CHECK" >>{self.out}'
        self.checks = [
            {"name": "build", "run": note, "setup": True},
            {"name": "any.lint", "run": note, "areas": ["*"]},
            {"name": "app.one", "run": note, "areas": ["app"], "group": "gate-app", "needs": ["build"]},
            {"name": "app.two", "run": note, "areas": ["app", "gate-app"], "group": "gate-app"},
            {"name": "app.deep", "run": note, "areas": ["app"], "when": "main"},
            {"name": "app.speed", "run": note, "areas": ["app"], "when": "main", "serial": True, "alone": True},
            {"name": "docs.words", "run": note, "areas": ["docs"], "serial": True},
        ]
        self.write("tools/checks/areas.toml", AREAS)
        self.listing()
        for path in ("app/a.txt", "lib/l.txt", "docs/d.md", "checks/app/gate.sh", "other.txt"):
            self.write(path, "one\n")
        sh("git", "init", "-q", "-b", "main", cwd=self.repo)
        sh("git", "add", "-A", cwd=self.repo)
        sh("git", "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "one", cwd=self.repo)
        sh("git", "checkout", "-q", "-b", "change", cwd=self.repo)

    def tearDown(self):
        shutil.rmtree(self.dir, ignore_errors=True)

    def write(self, path: str, text: str) -> None:
        (self.repo / path).parent.mkdir(parents=True, exist_ok=True)
        (self.repo / path).write_text(text)

    def listing(self) -> None:
        """The stand-in discover.py: these checks, and an area of the app's gate's own scripts."""
        found = {"checks": self.checks, "areas": {"gate-app": ["checks/app/**"], "docs": ["notes/**"]}}
        self.write("tools/checks/discover.py", f"import json\nprint(json.dumps({found!r}))\n")

    def commit(self) -> None:
        sh("git", "add", "-A", cwd=self.repo)
        sh("git", "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "more", cwd=self.repo)

    def gate(self, *args: str, **env_: str) -> subprocess.CompletedProcess:
        env = {k: v for k, v in os.environ.items() if not k.startswith("GATE_")}
        env.update({"IN_NIX_SHELL": "test", "GATE_STATE": str(self.state), **env_})
        return subprocess.run(["python3", "-I", str(self.repo / "tools/checks/run"), *args], cwd=self.repo, env=env,
                              text=True, capture_output=True, timeout=120, check=False)

    def plan(self, *args: str) -> list[str]:
        r = self.gate("--plan", *args)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        return [line.split()[0] for line in r.stdout.splitlines() if line.startswith("  ")]

    def ran(self) -> list[str]:
        return self.out.read_text().splitlines() if self.out.exists() else []

    def test_list_names_every_check(self):
        r = self.gate("--list")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout.splitlines(), ["build  [setup]", "any.lint", "app.one", "app.two", "app.deep  [main]",
                                                 "app.speed  [serial, alone, main]", "docs.words  [serial]"])

    def test_a_change_runs_the_checks_of_its_areas(self):
        self.assertEqual(self.plan(), [], "no change, no check")
        self.write("app/a.txt", "two\n")  # uncommitted: the working tree is the change
        self.assertEqual(self.plan(), ["build", "any.lint", "app.one", "app.two"], "its area's, any change's, and the step")
        self.commit()
        self.assertEqual(self.plan(), ["build", "any.lint", "app.one", "app.two"], "committed, against main")
        self.assertEqual(self.plan("--base", "HEAD"), [], "against another base")
        self.write("docs/new.md", "new\n")  # untracked
        self.assertEqual(self.plan("--base", "HEAD"), ["any.lint", "docs.words"])

    def test_an_area_widens_and_discover_adds_areas_and_paths(self):
        self.write("lib/l.txt", "two\n")
        self.assertEqual(self.plan(), ["build", "any.lint", "app.one", "app.two"], "`lib` widens to `app`")
        self.commit()
        self.write("checks/app/gate.sh", "two\n")
        self.assertEqual(self.plan("--base", "HEAD"), ["any.lint", "app.two"], "an area discover.py lists")
        self.commit()
        self.write("notes/n.md", "new\n")
        self.assertEqual(self.plan("--base", "HEAD"), ["any.lint", "docs.words"], "paths it adds to an area of the map")

    def test_a_path_in_no_area_and_core_run_every_check_but_the_deep_ones(self):
        quick = ["build", "any.lint", "app.one", "app.two", "docs.words"]
        self.write("other.txt", "two\n")
        r = self.gate("--plan")
        self.assertEqual(self.plan(), quick)
        self.assertIn("In no area, so every check is affected: other.txt\n", r.stdout)
        self.assertIn("Checks to run: 4 (+1 setup)\n", r.stdout)
        self.commit()
        self.write("tools/checks/new.py", "\n")
        self.assertEqual(self.plan("--base", "HEAD"), quick, "`core` widens to every area")

    def test_all_and_only(self):
        self.assertEqual(self.plan("--all"), [c["name"] for c in self.checks])
        self.assertEqual(self.plan("--only", "app.deep"), ["app.deep"])
        self.assertEqual(self.plan("--only", "app.one", "docs.words"), ["build", "app.one", "docs.words"])
        r = self.gate("--only", "app.nine")
        self.assertEqual((r.returncode, r.stderr), (1, "gate: no check `app.nine` (`just gate --list` has the names)\n"))
        self.assertEqual(self.ran(), [])

    def test_only_the_changes_specs_need_a_change_to_read(self):
        self.checks.append({"name": "e2e.changed", "run": f'cat "$GATE_CHANGED" >>{self.out}', "areas": ["app"]})
        self.listing()
        self.write("app/a.txt", "two\n")
        r = self.gate("--only", "app.one", "e2e.changed")
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn("--only reads no change: add --base REF, or name the specs to `just e2e`", r.stderr)
        self.assertEqual(self.ran(), [], "nothing runs, the others neither")
        r = self.gate("--only", "e2e.changed", "--base", "main")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("app/a.txt", self.ran())

    def test_a_run_runs_the_steps_then_the_checks_and_keeps_its_files(self):
        self.write("app/a.txt", "two\n")
        r = self.gate(IN_NIX_SHELL="")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        ran = self.ran()
        self.assertEqual(ran[0], "build", "the step first")
        self.assertEqual(sorted(ran), ["any.lint", "app.one", "app.two", "build"])
        self.assertLess(ran.index("app.one"), ran.index("app.two"), "a group's checks in order")
        self.assertIn("gate: no `no-such-dev-shell` on PATH", r.stdout)  # with one, it runs in the dev shell
        self.assertRegex(r.stdout, r"gate: 4 of 4 passed in \d+ s; \S+/state/checks/\d{8}-\d{6}-dirty\n$")
        rows = [json.loads(line) for line in (self.state / "results.jsonl").read_text().splitlines()]
        self.assertEqual([(row["check"], row["status"], row["scope"], row["sha"]) for row in rows],
                         [(name, "pass", "merge", None) for name in ("build", "any.lint", "app.one", "app.two")])
        run = self.state / "checks" / rows[0]["run"]
        self.assertEqual(rows[2]["log"], str(run / "logs/app.one.log"))
        self.assertEqual((run / "changed.txt").read_text(), "app/a.txt\n")
        self.assertTrue(json.loads((run / "summary.json").read_text())["passed"])
        self.assertFalse((run / "running").exists())
        # The typical seconds of the next plan are these passes'.
        self.assertRegex(self.gate("--plan").stdout, r"(?m)^  app\.one  \d+ s$")

    def test_a_check_is_run_with_the_runs_environment(self):
        self.checks.append({"name": "env.said", "run": f"env | grep -E '^(GATE_|TMPDIR=)' | sort >{self.out}", "areas": ["app"]})
        self.listing()
        r = self.gate("--only", "env.said", SALSA_SLOT="2")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        env = dict(line.split("=", 1) for line in self.ran())
        run = next((self.state / "checks").iterdir())
        self.assertEqual({k: v for k, v in env.items() if k != "TMPDIR"},
                         {"GATE_ROOT": str(self.repo), "GATE_SCOPE": "only", "GATE_CHECK": "env.said", "GATE_AREAS": "",
                          "GATE_CHANGED": str(run / "changed.txt"), "GATE_RUN_DIR": str(run),
                          "GATE_RUN_LOGS": str(run / "logs"), "GATE_STATE": str(self.state)})
        self.assertIn("gate-run-", env["TMPDIR"])
        self.assertFalse(Path(env["TMPDIR"]).exists(), "the run's TMPDIR is deleted")
        kind = sh("stat", "-f", "-c", "%T", str(Path(env["TMPDIR"]).parent), cwd=self.repo).strip()
        if os.access("/dev/shm", os.W_OK):
            self.assertIn(kind, ("tmpfs", "ramfs"), "the run's TMPDIR is in RAM")

    def test_a_failure_fails_the_run_and_a_failed_step_fails_what_needs_it(self):
        self.checks[0]["run"] = "echo the build said why; exit 3"
        self.checks.append({"name": "app.hangs", "run": "sleep 30 & sleep 30", "areas": ["app"], "timeout": 1})
        self.listing()
        self.commit()
        self.write("app/a.txt", "two\n")
        r = self.gate("--base", "HEAD")
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertRegex(r.stdout, r"(?m)^gate: FAIL  build  [\d.]+ s \(exit 3\)  \S+/logs/build\.log$")
        self.assertIn("gate: FAIL  app.one  0.0 s (not run: setup `build` failed)\n", r.stdout)
        self.assertRegex(r.stdout, r"(?m)^gate: FAIL  app\.hangs  [\d.]+ s \(timed out after 1 s\)  \S+/logs/app\.hangs\.log$")
        self.assertRegex(r.stdout, r"(?m)^gate: pass  app\.two  ")
        self.assertRegex(r.stdout, r"gate: 2 of 5 passed in \d+ s; FAILED: build app\.one app\.hangs; ")
        self.assertEqual(sorted(self.ran()), ["any.lint", "app.two"], "what needs no failed step ran")
        run = next((self.state / "checks").iterdir())
        self.assertEqual((run / "logs/build.log").read_text(), "the build said why\n")
        self.assertIn("gate: timed out after 1 s", (run / "logs/app.hangs.log").read_text())
        left = subprocess.run(["pgrep", "-f", "^sleep 30$"], capture_output=True, text=True).stdout.split()
        mine = [p for p in left if Path(f"/proc/{p}/cwd").resolve() == self.repo]
        self.assertEqual(mine, [], "a check that timed out left nothing running")

    def test_all_is_the_scope_main_and_runs_what_runs_alone_last(self):
        r = self.gate("--all")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        ran = self.ran()
        self.assertEqual(sorted(ran), sorted(c["name"] for c in self.checks))
        self.assertEqual(ran[-2:], ["docs.words", "app.speed"], "the serial ones after the rest, the alone ones last")
        rows = [json.loads(line) for line in (self.state / "results.jsonl").read_text().splitlines()]
        self.assertEqual({row["scope"] for row in rows}, {"main"})
        self.assertEqual({row["sha"] for row in rows}, {sh("git", "rev-parse", "HEAD", cwd=self.repo).strip()})

    def test_the_machines_turn_is_taken_when_there_is_one(self):
        hook = self.dir / "turn-hook"
        hook.write_text(f'#!/bin/sh\necho "$*" >>{self.dir / "turn.txt"}\nwhile [ "$1" != "--" ]; do shift; done; shift\nexec "$@"\n')
        hook.chmod(0o755)
        r = self.gate("--only", "any.lint", GATE_TURN=str(hook))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(self.ran(), ["any.lint"])
        said = (self.dir / "turn.txt").read_text().splitlines()
        self.assertEqual(len(said), 1, "once: under it GATE_TURN_HELD is set")
        self.assertRegex(said[0], rf"^--why just gate in {self.repo} -- \S+ {self.repo}/tools/checks/run --only any\.lint$")
        r = self.gate("--all", "--plan", GATE_TURN=str(hook))
        self.assertEqual((r.returncode, len((self.dir / "turn.txt").read_text().splitlines())), (0, 1), "a plan takes none")
        r = self.gate("--only", "any.lint", GATE_TURN=str(hook), GATE_TURN_HELD="a holder")
        self.assertEqual((r.returncode, len((self.dir / "turn.txt").read_text().splitlines())), (0, 1), r.stdout + r.stderr)
        r = self.gate("--all", GATE_TURN=str(hook))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertTrue((self.dir / "turn.txt").read_text().splitlines()[-1].startswith("--alone --why "), "every check: alone")


if __name__ == "__main__":
    unittest.main()
