"""tools/checks/e2e-room, in a repository of its own: a stand-in discover.py, an e2e.sh changed in
its history, and results and an e2e log of the tests' own.

    python3 -I -m unittest discover -s tools/checks -p test_e2e_room.py    (line.e2e-room)
"""

from __future__ import annotations

import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

TOOL = Path(__file__).resolve().parent / "e2e-room"

# A whole-suite try's log, cut short, as e2e.sh and Playwright's list reporter write it.
LOG = """\
e2e: 0 spec file(s) named (0 means the whole suite); try 1's output: /x/tmp/e2e/try-1

Running 6 tests using 6 workers

  ✓  1 [chromium] › tests/e2e/slow.spec.ts:10:1 › the slow one (1.5m)
  ✓  2 [chromium] › tests/e2e/slow.spec.ts:10:1 › the slow one (80.0s)
  ✓  3 [chromium] › tests/e2e/slow.spec.ts:20:1 › its other test (10.0s)
  ✘  4 [chromium] › tests/e2e/quick.spec.ts:5:1 › a quick one (500ms)
  ✓  5 [chromium] › tests/e2e/quick.spec.ts:5:1 › a quick one (700ms)
  -  6 [chromium] › tests/e2e/middle.spec.ts:7:3 › the middle one (30.0s)
  1 failed
  5 passed (3.0m)
"""


def git(repo: Path, *args: str) -> str:
    return subprocess.run(["git", "-C", str(repo), *args], capture_output=True, text=True, check=True).stdout.strip()


class E2eRoom(unittest.TestCase):
    def setUp(self) -> None:
        self.dir = Path(tempfile.mkdtemp(prefix="e2e-room."))
        self.addCleanup(shutil.rmtree, self.dir)
        repo = self.repo = self.dir / "repo"
        (repo / "tools/checks").mkdir(parents=True)
        shutil.copy(TOOL, repo / "tools/checks/e2e-room")
        self.discover(2400)
        git(repo, "init", "-q", "-b", "main")
        git(repo, "config", "user.email", "t@example.com")
        git(repo, "config", "user.name", "t")
        self.commits = {}
        for name, script in (("old", "workers=4\n"), ("now", "workers=6\n"), ("later", None)):
            if script is None:
                (repo / "README").write_text(name)
            else:
                (repo / "tools/checks/e2e.sh").write_text(script)
            git(repo, "add", "-A")
            git(repo, "commit", "-q", "-m", name)
            self.commits[name] = git(repo, "rev-parse", "HEAD")
        self.results = self.dir / "results.jsonl"
        self.log = self.dir / "e2e.log"
        self.log.write_text(LOG)

    def discover(self, timeout: int) -> None:
        checks = [{"name": "e2e.changed", "timeout": 1200}, {"name": "e2e", "timeout": timeout}]
        (self.repo / "tools/checks/discover.py").write_text(
            f"import json\nprint(json.dumps({{'checks': {checks!r}, 'areas': {{}}}}))\n")

    def write(self, *results: dict) -> None:
        with open(self.results, "w") as f:
            f.write("not json\n")
            for i, r in enumerate(results):
                row = {"check": "e2e", "scope": "main", "status": "pass", "message": "", "sha": self.commits["later"],
                       "t": f"2026-12-{10 + i:02d}T12:00:00-06:00", "run": f"run-{i}", "log": str(self.log), **r}
                f.write(json.dumps(row) + "\n")

    def run_it(self, *args: str) -> tuple[int, list[str]]:
        p = subprocess.run([sys.executable, "-I", str(self.repo / "tools/checks/e2e-room"), "--results", str(self.results), *args],
                           capture_output=True, text=True)
        self.assertEqual(p.stderr, "")
        return p.returncode, p.stdout.splitlines()

    def test_a_run_well_under_its_timeout_passes(self) -> None:
        self.write({"seconds": 1700.0, "t": "2026-12-08T12:00:00-06:00"}, {"seconds": 1500.0})
        rc, out = self.run_it()
        self.assertEqual(rc, 0, out)
        self.assertEqual(out[-1], f"e2e room: 1500 s of 2400 s (62%; kept under 80%) at {self.commits['later'][:8]}, "
                                  "the run run-1")
        self.assertIn("2026-12-08", out[1])
        self.assertIn("-67 s a day over the 2 runs of 1700 s to 1500 s", "\n".join(out))

    def test_a_run_over_the_room_fails_with_what_to_start_from(self) -> None:
        self.write({"seconds": 1500.0}, {"seconds": 2013.0, "status": "fail", "message": "exit 1"})
        rc, out = self.run_it()
        self.assertEqual(rc, 1, out)
        self.assertTrue(out[-1].startswith("e2e room: OVER: 2013 s of 2400 s (84%; kept under 80%)"), out[-1])
        text = "\n".join(out)
        self.assertIn("took 2013 s of 2400 s", text)
        self.assertIn("6 tests, 211 test seconds on 6 workers", text)
        # The spec files by their tests' seconds, tries summed (1.5 min + 80 s + 10 s), slowest first.
        files = [line.split() for line in out if line.strip().endswith(".spec.ts")]
        self.assertEqual([(f[0], f[-1]) for f in files],
                         [("180", "tests/e2e/slow.spec.ts"), ("30", "tests/e2e/middle.spec.ts"), ("1", "tests/e2e/quick.spec.ts")])
        self.assertIn("     170 s  tests/e2e/slow.spec.ts:10 the slow one", out)

    def test_its_room_and_the_timeout_are_settings(self) -> None:
        self.write({"seconds": 2013.0})
        self.assertEqual(self.run_it("--room", "0.9")[0], 0)
        self.assertEqual(self.run_it("--timeout", "3000")[0], 0)
        self.discover(3000)
        rc, out = self.run_it()
        self.assertEqual(rc, 0, out)
        self.assertIn("2013 s of 3000 s (67%; kept under 80%)", out[-1])

    def test_a_run_cut_off_by_its_timeout_fails(self) -> None:
        self.write({"seconds": 2408.2, "status": "fail", "message": "timed out after 2400 s"})
        rc, out = self.run_it("--room", "1.5")
        self.assertEqual(rc, 1, out)
        self.assertIn("cut off by its timeout", out[1])
        self.assertIn("e2e-room: the whole suite was cut off by its timeout", "\n".join(out))

    def test_a_flaky_run_is_judged_by_its_first_try_which_ran_the_whole_suite(self) -> None:
        self.write({"status": "flaky", "seconds": 30.0, "first_seconds": 2100.0, "log": "/gone/e2e.try2.log",
                    "first_log": str(self.log), "message": "failed (exit 1), then passed on try 2"})
        rc, out = self.run_it()
        self.assertEqual(rc, 1, out)
        self.assertIn("OVER: 2100 s", out[-1])
        self.assertIn(f"Of that run ({self.log})", "\n".join(out))

    def test_a_log_no_longer_kept_is_said(self) -> None:
        self.write({"seconds": 2100.0, "log": str(self.dir / "pruned/e2e.log")})
        rc, out = self.run_it()
        self.assertEqual(rc, 1, out)
        self.assertIn("is no longer kept", "\n".join(out))

    def test_only_runs_of_every_check_count(self) -> None:
        self.write({"seconds": 1500.0}, {"seconds": 2373.0, "scope": "merge"}, {"seconds": 2300.0, "check": "e2e.changed"},
                   {"seconds": 0.0, "status": "skip"})
        rc, out = self.run_it()
        self.assertEqual(rc, 0, out)
        self.assertIn("1500 s of 2400 s", out[-1])

    def test_a_run_before_the_scripts_last_change_is_not_judged(self) -> None:
        self.write({"seconds": 1500.0, "sha": self.commits["now"]}, {"seconds": 2300.0, "sha": self.commits["old"], "t": "2026-12-15T12:00:00-06:00"})
        rc, out = self.run_it()
        self.assertEqual(rc, 0, out)
        self.assertIn("(before tools/checks/e2e.sh last changed)", out[2])
        self.assertNotIn("before", out[1])
        self.assertNotIn("a day", "\n".join(out))  # 1500 s then 2300 s on other workers isn't growth
        self.assertEqual(out[-1], "e2e room: no run of every check has run tools/checks/e2e.sh as it is since "
                                  f"{self.commits['now'][:8]}: nothing to judge yet")

    def test_no_run_of_every_check_yet_is_nothing_to_judge(self) -> None:
        rc, out = self.run_it()
        self.assertEqual((rc, out[-1]), (0, f"e2e room: no run of every check with `e2e` in {self.results} yet: nothing to judge"))


if __name__ == "__main__":
    unittest.main()
