"""bench/run's own pieces that need no namespace, server or browser."""
from __future__ import annotations

import importlib.machinery
import importlib.util
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))


def load_run():
    loader = importlib.machinery.SourceFileLoader("bench_run", str(HERE / "run"))
    spec = importlib.util.spec_from_loader("bench_run", loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


run = load_run()


class StopGroup(unittest.TestCase):
    def test_a_scene_this_process_started_is_gone_as_soon_as_it_ends(self):
        # The scene's leader is this process's child, as inside a measure: once it has ended it
        # is a zombie until it is waited for, and a zombie's group is still there to killpg.
        # Unwaited, every stop took its whole 3 s, and the time it gave was 3 s late.
        with tempfile.TemporaryDirectory() as tmp:
            pid_file = Path(tmp) / "motion.pid"
            child = subprocess.Popen(["sleep", "60"], start_new_session=True)
            pid_file.write_text(f"{child.pid}\n")
            before = time.time() * 1000
            began = time.monotonic()
            told = run.stop_group(pid_file)
            took = time.monotonic() - began
            self.assertLess(took, 1.0, "the stop waited for a child that had ended")
            self.assertIsNotNone(told)
            self.assertGreaterEqual(told, before)
            self.assertLessEqual(told, before + took * 1000 + 1)
            self.assertFalse(pid_file.exists())
            with self.assertRaises(ProcessLookupError):
                import os
                os.killpg(child.pid, 0)

    def test_no_scene_is_no_stop(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.assertIsNone(run.stop_group(Path(tmp) / "motion.pid"))
            (Path(tmp) / "motion.pid").write_text("not a pid\n")
            self.assertIsNone(run.stop_group(Path(tmp) / "motion.pid"))


if __name__ == "__main__":
    unittest.main()
