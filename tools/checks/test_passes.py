"""tools/checks/passes, on a results.jsonl and run directories of its own.

    python3 -I -m unittest discover -s tools/checks -p test_passes.py    (line.passes)
"""

from __future__ import annotations

import datetime as dt
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

TOOL = Path(__file__).resolve().parent / "passes"
TZ = dt.timezone(dt.timedelta(hours=-6))
DAY = dt.datetime(2026, 12, 6, tzinfo=TZ)


def at(hour: int, minute: int, second: int = 0) -> dt.datetime:
    return DAY.replace(hour=hour, minute=minute, second=second)


class Passes(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="test-passes-"))
        self.addCleanup(subprocess.run, ["rm", "-rf", str(self.tmp)])
        self.results: list[dict] = []

    def run_dir(self, name: str, pauses: list[str] | None = None) -> Path:
        logs = self.tmp / name / "logs"
        logs.mkdir(parents=True)
        if pauses is not None:
            (logs / "vm-pauses.log").write_text("# vm-pauses: a header\n" + "".join(p + "\n" for p in pauses))
        return logs

    def result(self, run: str, check: str, seconds: float, ended: dt.datetime, *, status="pass", key="k2",
               at_s: float = 100.0, run_end: dt.datetime | None = None, kept=True, scope="merge"):
        """A result as `just gate` writes it: `t` is the run's end, `at` the check's end from the run's start."""
        log = self.tmp / run / "logs" / f"{check}.log"
        if kept:
            log.parent.mkdir(parents=True, exist_ok=True)
            log.write_text("ok\n")
            os.utime(log, (ended.timestamp(), ended.timestamp()))
        self.results.append({"check": check, "key": key, "status": status, "seconds": seconds, "log": str(log),
                             "at": at_s, "t": (run_end or ended + dt.timedelta(minutes=20)).isoformat(),
                             "scope": scope, "run": run})

    def passes(self, *args: str) -> subprocess.CompletedProcess:
        path = self.tmp / "results.jsonl"
        path.write_text("".join(json.dumps(r) + "\n" for r in self.results) + "not json\n")
        # The tool prints the machine's local time: the tests' zone, wherever they run.
        return subprocess.run([sys.executable, "-I", str(TOOL), *args, "--results", str(path)],
                              capture_output=True, text=True, timeout=30,
                              env={**os.environ, "TZ": "CST6"})

    def test_the_last_passes_of_the_command_as_it_is_now_and_their_medians(self):
        self.result("r0", "demo.x", 99.0, at(6, 0), key="k1")  # its command before: not counted
        self.result("r0b", "demo.x", 50.0, at(6, 30), status="fail")  # a failure: not counted
        for i, secs in enumerate([3.0, 4.0, 2.0, 30.0, 20.0, 12.0, 5.0]):
            self.run_dir(f"r{i + 1}", [])
            self.result(f"r{i + 1}", "demo.x", secs, at(7 + i, 0))
        out = self.passes("demo.x")
        self.assertEqual(out.returncode, 0, out.stderr)
        lines = out.stdout.splitlines()
        self.assertEqual(lines[0], "demo.x: its last 5 pass(es), newest last")
        self.assertEqual([ln.split()[3] for ln in lines[1:6]], ["2.0", "30.0", "20.0", "12.0", "5.0"])
        self.assertIn("2026-12-06 09:00", lines[1])  # the check's own end, not the run's `t`
        self.assertTrue(all("nothing recorded" in ln for ln in lines[1:6]), out.stdout)
        self.assertEqual(lines[6], "demo.x: median of the last 5 12.0 s (its typical time); "
                                   "of the last 7, median 5.0 s, quickest 2.0 s")
        self.assertNotIn("99.0", out.stdout)

    def test_what_the_run_recorded_while_each_ran(self):
        self.run_dir("slow", [
            # Began 10 s into the check, ran 30 s: it overlaps.
            f"{at(9, 0, 10).isoformat()} slow 30.0 s: ready work ran 42.9× slower (the waits for a CPU 6.0×, "
            "the host's speed 7.1×); the CPUs 100 % busy; the most CPU: rustc 2.00 cores",
            f"{at(9, 0, 20).isoformat()} slow 5.0 s: ready work ran 8.0× slower (the waits for a CPU 1.0×, "
            "the host's speed 8.0×); the CPUs 100 % busy; the most CPU: none counted",
        ])
        self.result("slow", "demo.x", 50.0, at(9, 0, 50))
        self.run_dir("paused", [
            f"{at(10, 0, 5).isoformat()} paused 15.2 s (real clock 15.2 s): the whole VM stopped, no other task ran",
        ])
        self.result("paused", "demo.x", 20.0, at(10, 0, 20))
        self.run_dir("before", [
            # Over 1 s before the check began: not its.
            f"{at(11, 0, 0).isoformat()} slow 10.0 s: ready work ran 9.0× slower (the waits for a CPU 9.0×, "
            "the host's speed 1.0×); the CPUs 100 % busy; the most CPU: none counted",
        ])
        self.result("before", "demo.x", 5.0, at(11, 0, 20))
        self.result("gone", "demo.x", 6.0, at(12, 0), kept=False)
        self.result("bare", "demo.x", 4.0, at(13, 0))  # a log, and no vm-pauses.log beside it
        out = self.passes("demo.x")
        self.assertEqual(out.returncode, 0, out.stderr)
        slow, paused, before, gone, bare = out.stdout.splitlines()[1:6]
        self.assertIn("slow: ready work up to 42.9× slower (the host's speed up to 8.0×)", slow)
        self.assertIn("1 pause(s) of the VM, 15.2 s", paused)
        self.assertIn("nothing recorded", before)
        self.assertIn("not kept (run gone)", gone)
        self.assertIn("2026-12-06 12:20", gone)  # no log: the run's end is all there is
        self.assertIn("no vm-pauses.log in its run", bare)

    def test_what_ran_beside_it_in_its_run(self):
        self.run_dir("r", [])
        self.result("r", "demo.x", 10.0, at(9, 0), at_s=100.0)  # ran from 90 to 100 s
        self.result("r", "00.rust.clippy", 60.0, at(9, 1), at_s=150.0)  # 90 to 150: beside
        self.result("r", "e2e.changed", 30.0, at(9, 0), at_s=95.0)  # 65 to 95: beside
        self.result("r", "demo.before", 5.0, at(8, 59), at_s=90.0)  # ended as it began: not beside
        self.result("r", "demo.after", 5.0, at(9, 1), at_s=110.0)  # began as it ended: not beside
        self.result("other", "00.rust.test", 100.0, at(9, 0), at_s=100.0)  # another run's
        out = self.passes("demo.x")
        self.assertEqual(out.returncode, 0, out.stderr)
        self.assertIn("beside 2 (00.rust.clippy, e2e.changed);", out.stdout.splitlines()[1])

    def test_until_reads_the_passes_there_were_then(self):
        for i, secs in enumerate([20.0, 21.0, 22.0, 3.0, 3.0, 3.0]):
            self.run_dir(f"r{i}", [])
            self.result(f"r{i}", "demo.x", secs, at(7 + i, 0), run_end=at(7 + i, 10))
        out = self.passes("demo.x", "--until", "2026-12-06T09:10:00-06:00")
        self.assertEqual(out.returncode, 0, out.stderr)
        self.assertEqual(out.stdout.splitlines()[-1], "demo.x: median of the last 3 21.0 s (its typical time); "
                                                      "of the last 3, median 21.0 s, quickest 20.0 s")
        # A time with no offset is the machine's local time; one before every pass finds none.
        out = self.passes("demo.x", "--until", "2026-12-05T00:00")
        self.assertEqual(out.returncode, 1)
        self.assertIn("demo.x: no pass of its command by 2026-12-05 00:00", out.stdout)

    def test_a_name_with_no_pass_fails_and_the_others_are_still_listed(self):
        self.run_dir("r", [])
        self.result("r", "demo.x", 3.0, at(9, 0))
        self.result("r", "demo.failing", 3.0, at(9, 0), status="fail")
        out = self.passes("demo.nope", "demo.failing", "demo.x")
        self.assertEqual(out.returncode, 1)
        self.assertIn("demo.nope: no pass of its command as it is now", out.stdout)
        self.assertIn("demo.failing: no pass of its command as it is now", out.stdout)
        self.assertIn("demo.x: its last 1 pass(es)", out.stdout)

    def test_no_results_file_says_so(self):
        out = subprocess.run([sys.executable, "-I", str(TOOL), "demo.x", "--results", str(self.tmp / "none")],
                             capture_output=True, text=True, timeout=30)
        self.assertEqual(out.returncode, 2)
        self.assertIn("can't read the results", out.stderr)


if __name__ == "__main__":
    unittest.main()
