"""wall-clock.py's own tests: what it takes for a reading of the wall clock, and the reason it wants."""

import importlib.util
import tempfile
import unittest
from pathlib import Path

spec = importlib.util.spec_from_file_location("wall_clock", Path(__file__).with_name("wall-clock.py"))
wall_clock = importlib.util.module_from_spec(spec)
spec.loader.exec_module(wall_clock)


def found(text: str) -> list[str]:
    with tempfile.TemporaryDirectory() as d:
        f = Path(d) / "x.sh"
        f.write_text(text)
        return wall_clock.problems(f)


class WallClock(unittest.TestCase):
    def test_readings(self):
        for line in ['t0=$(date +%s%N)', 'deadline=$(($(date +%s) + 5))', 'now=$(date -u +%s)',
                     'start=$(date +%s.%N)', "x=$(date '+%s')", 'drawn=$(date +%s%3N)', 'end=$((SECONDS + 3))',
                     '((SECONDS < end))', 'echo $SECONDS', 'end = time.time() + 5', 't = time.time_ns()',
                     'n = datetime.datetime.now(datetime.timezone.utc)', 'const d = Date.now() + 5;']:
            self.assertEqual(len(found(line + "\n")), 1, line)

    def test_not_readings(self):
        for line in ['t=$(date -d "$1" +%s)', 'TODAY=$(date -u +%Y-%m-%dT00:00:00Z)', 't0=$(mono_ms)',
                     't0=$(stamp)', 'until_ok() { # SECONDS CMD...', 'end = time.monotonic() + 5',
                     'const d = performance.now();']:
            self.assertEqual(found(line + "\n"), [], line)

    def test_a_reason_on_the_line_or_above(self):
        self.assertEqual(found("now=$(date +%s) # wall clock: expires_at is on it\n"), [])
        self.assertEqual(found("# wall clock: expires_at is on it\nnow=$(date +%s)\n"), [])
        self.assertEqual(len(found("# wall clock: expires_at is on it\n\nnow=$(date +%s)\n")), 1)
        self.assertEqual(len(found("now=$(date +%s) # the wall clock\n")), 1)


if __name__ == "__main__":
    unittest.main()
