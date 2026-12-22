"""product-report.py's own tests: a gate highlight with no row, a row that names nothing or a test
that doesn't exist, and a picture that is missing each fail.

    python3 -m unittest discover -s checks/docs -p 'test_*.py'
"""

from __future__ import annotations

import importlib.machinery
import importlib.util
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import parity  # noqa: E402

loader = importlib.machinery.SourceFileLoader("product_report", str(HERE / "product-report.py"))
spec = importlib.util.spec_from_loader("product_report", loader)
report = importlib.util.module_from_spec(spec)
loader.exec_module(report)


class FakeWorld(parity.World):
    """One e2e spec and a few checks."""

    def __init__(self, root: Path):
        super().__init__(root)
        (root / "web/tests/e2e").mkdir(parents=True)
        (root / "web/tests/e2e/app-guides.spec.ts").write_text(
            "test('the guides walked @app', async () => {});\n"
            "test.skip('a skipped one', async () => {});\n")
        self._checks = {"old-page.tests.listed", "docs.parity.table", "docs.measures", "app.quick-start",
                        "53.app.rules", "e2e"}


def table(rows: dict[str, str]) -> str:
    lines = ["# Report", "", "## The gate", "", "| Gate highlight | Held by |", "|---|---|"]
    lines += [f"| **{k}** | {v} |" for k, v in rows.items()]
    return "\n".join(lines + ["", "## After", "", "| Gate highlight | x |", "|---|---|", "| Not one | x |", ""])


GOOD = {
    report.GATE[0]: "`check:old-page.tests.listed`, `check:e2e`",
    report.GATE[1]: "`check:docs.parity.table`",
    report.GATE[2]: "`check:docs.measures`",
    report.GATE[3]: "`e2e:app-guides.spec.ts:the guides walked`",
    report.GATE[4]: "`check:app.quick-start`",
    report.GATE[5]: "`check:53.app.rules`",
}


class ProductReport(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.world = FakeWorld(self.root)
        self.base = self.root / "docs/reports"
        (self.base / "product").mkdir(parents=True)
        (self.base / "product/shot.png").write_bytes(b"png")

    def tearDown(self):
        self.tmp.cleanup()

    def faults(self, text: str) -> list[str]:
        return report.check(text, self.base, self.world)

    def test_a_good_report_passes(self):
        text = table(GOOD) + "![](product/shot.png) [the parity table](../guacamole-parity.md#x) [web](https://x.test/a)\n"
        (self.root / "docs/guacamole-parity.md").write_text("x")
        self.assertEqual(self.faults(text), [])

    def test_a_highlight_with_no_row_fails(self):
        rows = dict(GOOD)
        del rows[report.GATE[3]]
        self.assertEqual(self.faults(table(rows)), [f"the gate has no row for {report.GATE[3]!r}"])

    def test_a_row_that_names_nothing_or_a_missing_test_fails(self):
        rows = dict(GOOD)
        rows[report.GATE[1]] = "the parity check"
        rows[report.GATE[2]] = "`check:docs.gone`"
        rows[report.GATE[3]] = "`e2e:app-guides.spec.ts:a skipped one`"
        faults = self.faults(table(rows))
        self.assertEqual(len(faults), 3, faults)
        self.assertIn("names no check or test", faults[0])
        self.assertIn("no check named docs.gone", faults[1])
        self.assertIn("is skipped", faults[2])

    def test_an_unknown_or_doubled_row_fails(self):
        text = table({**GOOD, "Something else": "`check:e2e`"})
        text = text.replace("| **The quick start's time** |", "| The quick start's time | `check:e2e` |\n| **The quick start's time** |")
        faults = self.faults(text)
        self.assertTrue(any("isn't one of the milestone's gate highlights" in f for f in faults), faults)
        self.assertTrue(any("has a row already" in f for f in faults), faults)

    def test_a_missing_picture_or_link_fails(self):
        faults = self.faults(table(GOOD) + "![](product/gone.png)\n[x](../nope.md)\n")
        self.assertEqual([f.split(": ", 1)[1] for f in faults], ["product/gone.png doesn't exist", "../nope.md doesn't exist"])

    def test_no_gate_section_fails(self):
        self.assertEqual(self.faults("# Report\n"), ["no section `## The gate`"])


if __name__ == "__main__":
    unittest.main()
