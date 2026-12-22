"""snippets.py's own tests: a snippet that differs from its file, or names none, fails.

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
import snippets

SOURCE = """def outer():
    def inner(x):
        return x + 1

    return inner
"""


class Snippets(unittest.TestCase):
    def setUp(self) -> None:
        self.dir = tempfile.TemporaryDirectory()
        self.root = Path(self.dir.name)
        (self.root / "src").mkdir()
        (self.root / "src/code.py").write_text(SOURCE)

    def tearDown(self) -> None:
        self.dir.cleanup()

    def problems(self, guide: str) -> list[str]:
        path = self.root / "guide.md"
        path.write_text(guide)
        with redirect_stdout(io.StringIO()):
            return snippets.check(path, self.root)

    def test_a_run_of_the_file_s_lines_holds_dedented(self) -> None:
        guide = "Text.\n\n<!-- snippet: src/code.py -->\n```python\ndef inner(x):\n    return x + 1\n```\n"
        self.assertEqual(self.problems(guide), [])

    def test_a_changed_line_fails(self) -> None:
        guide = "<!-- snippet: src/code.py -->\n```python\ndef inner(x):\n    return x + 2\n```\n"
        [problem] = self.problems(guide)
        self.assertIn("isn't in src/code.py", problem)

    def test_lines_out_of_order_or_with_one_left_out_fail(self) -> None:
        guide = "<!-- snippet: src/code.py -->\n```python\ndef outer():\n    return inner\n```\n"
        self.assertEqual(len(self.problems(guide)), 1)

    def test_a_block_with_no_marker_fails(self) -> None:
        guide = "<!-- snippet: src/code.py -->\n```python\ndef outer():\n```\n\nThen:\n\n```sh\nls\n```\n"
        [problem] = self.problems(guide)
        self.assertIn("guide.md:8: a code block with no", problem)

    def test_a_marker_naming_no_file_fails(self) -> None:
        guide = "<!-- snippet: src/gone.py -->\n```python\ndef outer():\n```\n"
        [problem] = self.problems(guide)
        self.assertIn("src/gone.py, which isn't a file", problem)

    def test_a_guide_with_no_snippet_fails(self) -> None:
        self.assertEqual(len(self.problems("Only words.\n")), 1)


if __name__ == "__main__":
    unittest.main()
