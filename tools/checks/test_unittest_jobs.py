"""Tests of tools/checks/unittest_jobs.py, on directories of fixture tests of their own:
`python3 -I -m unittest discover -s tools/checks -p test_unittest_jobs.py` (checks/harness/gate.sh's
`unittest-jobs`)."""

import os
import shutil
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

RUNNER = Path(__file__).resolve().parent / "unittest_jobs.py"

# Each of the two waits until the other has started: they pass only when they run at once.
TOGETHER = """
import os, time, unittest
from pathlib import Path

HERE = Path(__file__).parent

def meet(me, other):
    (HERE / me).write_text(str(os.getpid()))
    deadline = time.monotonic() + 30
    while not (HERE / other).exists():
        if time.monotonic() > deadline:
            raise AssertionError(f"{other} never started beside {me}")
        time.sleep(0.01)

class Together(unittest.TestCase):
    def test_one(self):
        meet("one", "two")

    def test_two(self):
        meet("two", "one")
"""

MIXED = """
import os, sys, unittest

class Mixed(unittest.TestCase):
    def test_passes(self):
        os.environ["UNITTEST_JOBS_LEFT"] = "1"
        sys.argv = ["changed"]

    def test_fails(self):
        self.assertEqual(1, 2, "one is not two")

    def test_errs(self):
        raise RuntimeError("an error of the test's own")

    @unittest.skip("not today")
    def test_skipped(self):
        pass

class WithFixtures(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.ready = True

    def test_has_its_class_fixture(self):
        self.assertTrue(self.ready)
"""


class UnittestJobs(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp(prefix="unittest-jobs-"))
        self.addCleanup(shutil.rmtree, self.dir, ignore_errors=True)

    def write(self, name: str, text: str) -> None:
        (self.dir / name).write_text(textwrap.dedent(text))

    def run_it(self, *args: str) -> subprocess.CompletedProcess:
        return subprocess.run([sys.executable, "-I", str(RUNNER), *args], capture_output=True, text=True, timeout=120)

    def test_tests_run_side_by_side_in_processes_of_their_own(self):
        self.write("test_together.py", TOGETHER)
        r = self.run_it("--jobs", "2", str(self.dir))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("ok", r.stdout)
        self.assertRegex(r.stdout, r"Ran 2 tests in [0-9.]+s, 2 at a time\n\nOK\n$")
        pids = {(self.dir / n).read_text() for n in ("one", "two")}
        self.assertEqual(len(pids), 2, "each in a worker of its own")
        self.assertNotIn(str(os.getpid()), pids)

    def test_failures_errors_and_skips_are_said_as_unittest_says_them(self):
        self.write("test_mixed.py", MIXED)
        r = self.run_it("--jobs", "3", str(self.dir))
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        out = r.stdout
        for line in (r"^ok +[0-9.]+ s  test_mixed\.Mixed\.test_passes$", r"^FAIL +[0-9.]+ s  test_mixed\.Mixed\.test_fails$",
                     r"^ERROR +[0-9.]+ s  test_mixed\.Mixed\.test_errs$", r"^skip +[0-9.]+ s  test_mixed\.Mixed\.test_skipped$",
                     r"^ok +[0-9.]+ s  test_mixed\.WithFixtures\.test_has_its_class_fixture$"):
            self.assertRegex(out, f"(?m){line}")
        self.assertRegex(out, r"FAIL: test_mixed\.Mixed\.test_fails\n-+\nTraceback[^=]*AssertionError: 1 != 2 : one is not two")
        self.assertRegex(out, r"ERROR: test_mixed\.Mixed\.test_errs\n-+\nTraceback[^=]*RuntimeError: an error of the test's own")
        self.assertRegex(out, r"Ran 5 tests in [0-9.]+s, 3 at a time\n\nFAILED \(failures and errors=2\)\n$")

    def test_a_pattern_picks_the_files(self):
        self.write("test_mixed.py", MIXED)
        self.write("check_together.py", TOGETHER)
        r = self.run_it("--jobs", "2", str(self.dir), "check_*.py")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertNotIn("test_mixed", r.stdout)
        self.assertIn("Ran 2 tests", r.stdout)

    def test_a_module_that_does_not_import_fails_the_run(self):
        self.write("test_together.py", TOGETHER)
        self.write("test_broken.py", "import no_such_module_here\n")
        r = self.run_it(str(self.dir))
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn("test_broken", r.stdout)
        self.assertIn("ModuleNotFoundError: No module named 'no_such_module_here'", r.stdout)
        self.assertTrue(r.stdout.endswith("FAILED (discovery errors=1)\n"), r.stdout)
        self.assertFalse((self.dir / "one").exists(), "no test runs")

    def test_no_tests_fails(self):
        self.write("helper.py", "X = 1\n")
        r = self.run_it(str(self.dir))
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn(f"NO TESTS RAN: none in {self.dir} matching test_*.py", r.stdout)

    def test_a_worker_that_dies_fails_the_run_and_does_not_hang_it(self):
        self.write("test_dies.py", """
            import os, unittest

            class Dies(unittest.TestCase):
                def test_ends_its_process(self):
                    os._exit(3)
            """)
        r = self.run_it("--jobs", "1", str(self.dir))
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertRegex(r.stdout, r"ERROR: test_dies\.Dies\.test_ends_its_process\n-+\nits worker process died")

    def test_usage(self):
        r = self.run_it("--jobs", "0", str(self.dir))
        self.assertEqual(r.returncode, 2)
        self.assertIn("--jobs takes a whole number from 1, not 0", r.stderr)
        r = self.run_it(str(self.dir / "nope"))
        self.assertEqual(r.returncode, 2)
        self.assertIn("no directory", r.stderr)


if __name__ == "__main__":
    unittest.main()
