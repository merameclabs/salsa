"""checks/test-ids/test-ids.py: what makes it fail, on sources and tests of its own."""

import importlib.util
import unittest
from pathlib import Path

spec = importlib.util.spec_from_file_location("test_ids", Path(__file__).with_name("test-ids.py"))
ids = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ids)

APP = """
  <p data-testid="app-session-status">…</p>
  h('input', { testid: 'salsa-targets-search' });
  const props = { testid: `salsa-target-${target.name}` };
  <dd data-testid={`app-details-${key}`}>{value}</dd>
  <Choice testId="app-prefs-sound" />
  <a data-testid={`app-${kind}`}></a>
  f'<button data-testid="site-open-{esc(name)}">'
"""


class Missing(unittest.TestCase):
    def missing(self, test: str) -> list[str]:
        return ids.missing(test, ids.Known(APP))

    def test_ids_the_source_has_or_builds_are_there(self):
        self.assertEqual(self.missing("""
          page.getByTestId('app-session-status');
          page.getByTestId("salsa-targets-search");
          page.getByTestId(`salsa-target-${name}`);
          page.getByTestId('salsa-target-dev-ssh');
          page.getByTestId('app-details-transport');
          page.getByTestId('app-prefs-sound-on');
          page.getByTestId('site-open-dev-ssh');
          page.locator('[data-testid="app-session-status"]');
          page.locator('a[data-testid^="salsa-target-"]');
        """), [])

    def test_a_renamed_id_fails(self):
        self.assertEqual(self.missing("page.getByTestId('app-search')"), ["app-search"])
        self.assertEqual(self.missing("page.locator('[data-testid=\"app-recordings-table\"] tr')"), ["app-recordings-table"])

    def test_a_renamed_prefix_fails(self):
        self.assertEqual(self.missing("page.getByTestId(`app-target-${name}`)"), ["app-target-${"])
        self.assertEqual(self.missing("page.locator('[data-testid^=\"app-recording-\"]')"), ["app-recording-"])

    def test_a_template_of_one_part_makes_no_id(self):
        # `app-${kind}` is in the source: it doesn't make every app- id.
        self.assertEqual(self.missing("page.getByTestId('app-target-dev-ssh')"), ["app-target-dev-ssh"])

    def test_an_id_the_test_sets_itself_is_there(self):
        self.assertEqual(self.missing("""
          targets.dataset.testid = 'test-targets';
          await page.setContent('<div data-testid="test-host"></div>');
          page.getByTestId('test-targets'); page.getByTestId('test-host');
        """), [])

    def test_the_tree_s_tests_are_all_there(self):
        self.assertEqual(ids.main([]), 0)


if __name__ == "__main__":
    unittest.main()
