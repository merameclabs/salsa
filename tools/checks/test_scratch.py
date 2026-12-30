"""Tests of tools/checks/scratch.py: `python3 -I -m unittest discover -s tools/checks -p test_scratch.py`
(checks/line/gate.sh's `scratch`)."""

import contextlib
import io
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
import scratch  # noqa: E402

TOOL = Path(scratch.__file__)
SAY = "import os, pathlib; t = os.environ['TMPDIR']; pathlib.Path(t, 'a').write_text('a'); print(t)"


def run(mb: str, *command: str) -> subprocess.CompletedProcess:
    return subprocess.run([sys.executable, "-I", str(TOOL), mb, *command], capture_output=True, text=True)


class ScratchTest(unittest.TestCase):
    def parent(self, need: int, *, system_in_ram: bool = False, writable: bool = True, free: int = 1000) -> str | None:
        with (mock.patch.object(scratch, "in_ram", return_value=system_in_ram),
              mock.patch.object(scratch.os, "access", return_value=writable),
              mock.patch.object(scratch, "free_mb", return_value=free)):
            return scratch.parent(need)

    def test_ram_is_taken_when_there_is_enough_of_it(self):
        self.assertEqual(self.parent(0), "/dev/shm")
        self.assertEqual(self.parent(1000), "/dev/shm")
        self.assertIsNone(self.parent(1001), "too little is free")
        self.assertIsNone(self.parent(0, writable=False))
        self.assertIsNone(self.parent(0, system_in_ram=True), "the system's is in RAM already")

    def test_what_is_free_is_no_more_than_the_machines_memory(self):
        with (mock.patch.object(scratch.shutil, "disk_usage", return_value=mock.Mock(free=900 << 20)),
              mock.patch.object(scratch.Path, "read_text", return_value="MemTotal: 9 kB\nMemAvailable:  204800 kB\n")):
            self.assertEqual(scratch.free_mb("/dev/shm"), 200)

    def test_a_command_has_a_directory_of_its_own_and_keeps_its_exit_code(self):
        r = run("0", sys.executable, "-c", SAY + "; raise SystemExit(7)")
        self.assertEqual(r.returncode, 7, r.stderr)
        said, tmp = r.stdout.splitlines()
        self.assertIn(tmp, said)
        self.assertFalse(Path(tmp).exists(), "it is removed after")
        if os.access("/dev/shm", os.W_OK):
            self.assertIn("in RAM", said)

    def test_with_too_little_ram_it_says_the_files_are_on_the_disk(self):
        out = io.StringIO()
        with (mock.patch.object(scratch, "in_ram", return_value=False),
              mock.patch.object(scratch, "free_mb", return_value=1000), contextlib.redirect_stdout(out)):
            self.assertEqual(scratch.main(["1001", "true"]), 0)
        self.assertIn(f"on the disk, in {tempfile.gettempdir()}/salsa-test-", out.getvalue())
        self.assertIn("1001 MB", out.getvalue())


if __name__ == "__main__":
    unittest.main()
