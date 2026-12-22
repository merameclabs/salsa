"""theme.py's own tests: a property an element reads that the guide doesn't list fails, and so
does one the guide lists that nothing reads.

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
import theme

ELEMENTS = """// `--salsa-terminal-*` names a family, not a property.
const PROPERTIES = { background: '--salsa-background', red: '--salsa-terminal-red' };
const css = `.box { background: var(--salsa-background, #000); }`;
const made = `--salsa-terminal-${name}`;
"""

GUIDE = """# The guide

## Theming

| Property | What it colours |
|---|---|
| `--salsa-background` | the box |
| `--salsa-terminal-red` | red |

## Another section

| `--salsa-elsewhere` | not the theme's |
"""


class Theme(unittest.TestCase):
    def setUp(self) -> None:
        self.dir = tempfile.TemporaryDirectory()
        self.root = Path(self.dir.name)
        for top in theme.SOURCES:
            (self.root / top).mkdir(parents=True)
        self.elements = self.root / theme.SOURCES[0] / "index.ts"
        self.elements.write_text(ELEMENTS)

    def tearDown(self) -> None:
        self.dir.cleanup()

    def problems(self, guide: str) -> list[str]:
        path = self.root / "guide.md"
        path.write_text(guide)
        with redirect_stdout(io.StringIO()):
            return theme.check(path, self.root)

    def test_every_property_read_is_listed(self) -> None:
        self.assertEqual(self.problems(GUIDE), [])

    def test_a_property_read_but_not_listed_fails(self) -> None:
        self.elements.write_text(ELEMENTS + "const more = 'var(--salsa-terminal-cursor)';\n")
        problems = self.problems(GUIDE)
        self.assertEqual(len(problems), 1)
        self.assertIn("reads --salsa-terminal-cursor", problems[0])

    def test_a_property_in_the_client_counts_and_tests_do_not(self) -> None:
        (self.root / theme.SOURCES[1] / "a.ts").write_text("const x = '--salsa-client-thing';\n")
        (self.root / theme.SOURCES[1] / "a.test.ts").write_text("const x = '--salsa-test-only';\n")
        problems = self.problems(GUIDE)
        self.assertEqual(len(problems), 1)
        self.assertIn("--salsa-client-thing", problems[0])

    def test_a_property_listed_but_not_read_fails(self) -> None:
        guide = GUIDE.replace("| `--salsa-terminal-red` | red |", "| `--salsa-terminal-red` | red |\n| `--salsa-gone` | nothing |")
        problems = self.problems(guide)
        self.assertEqual(len(problems), 1)
        self.assertIn("lists --salsa-gone", problems[0])

    def test_a_guide_with_no_section_fails(self) -> None:
        problems = self.problems("# The guide\n\nNo theming here.\n")
        self.assertTrue(any("no section" in p for p in problems))
        self.assertTrue(any("reads --salsa-background" in p for p in problems))


if __name__ == "__main__":
    unittest.main()
