"""shots.py's own tests: a picture that isn't there, or that no test takes, fails.

    python3 -m unittest discover -s checks/embed -p 'test_*.py'
"""

from __future__ import annotations

import io
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import shots


class Shots(unittest.TestCase):
    def setUp(self) -> None:
        self.dir = tempfile.TemporaryDirectory()
        root = Path(self.dir.name)
        (root / "images").mkdir()
        (root / "tests").mkdir()
        (root / "images" / "a.png").write_bytes(b"png")
        (root / "images" / "b.png").write_bytes(b"png")
        (root / "tests" / "x.spec.ts").write_text("await guideShot(page.getByTestId('t'),\n  'a.png');\n")
        self.guide = root / "guide.md"
        self.tests = root / "tests"

    def tearDown(self) -> None:
        self.dir.cleanup()

    def problems(self, text: str) -> list[str]:
        self.guide.write_text(text)
        with redirect_stdout(io.StringIO()):
            return shots.check(self.guide, self.tests)

    def test_a_picture_a_test_takes_holds(self) -> None:
        self.assertEqual(self.problems("See ![the terminal](images/a.png).\n"), [])

    def test_a_picture_taken_with_options_holds(self) -> None:
        (self.tests / "y.spec.ts").write_text("await guideShot(page, 'b.png', { volatile: [page.getByTestId('t')] });\n")
        self.assertEqual(self.problems("![b](images/b.png)\n"), [])

    def test_a_picture_named_in_code_is_an_example(self) -> None:
        self.assertEqual(self.problems("A guide names one as `![what](images/NAME.png)`.\n"), [])

    def test_a_missing_picture_fails(self) -> None:
        [problem] = self.problems("![gone](images/c.png)\n")
        self.assertIn("images/c.png isn't a file", problem)

    def test_a_picture_no_test_takes_fails(self) -> None:
        [problem] = self.problems("![stale](images/b.png)\n")
        self.assertIn("no test", problem)
        self.assertIn("b.png", problem)


if __name__ == "__main__":
    unittest.main()
