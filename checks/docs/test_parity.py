"""parity.py's own tests: a table that names no test, or one that doesn't exist, fails.

    python3 -m unittest discover -s checks/docs -p 'test_*.py'
"""

from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import parity  # noqa: E402


class FakeWorld(parity.World):
    """A repository of a few files: one e2e spec, one unit test file, Rust tests."""

    def __init__(self, root: Path):
        super().__init__(root)
        (root / "web/tests/e2e").mkdir(parents=True)
        (root / "web/tests/e2e/app-users.spec.ts").write_text(
            "test('an admin turns a user off @app', async () => {});\n"
            "test(\"a person's own page @app\", async () => {});\n"
            "test.describe('a group', () => { test(`a ${kind} desktop opens`, async () => {}); });\n"
            "test.skip('a skipped test', async () => {});\n"
            "test.fixme('a test to fix', async () => {});\n")
        (root / "web/app/src").mkdir(parents=True)
        (root / "web/app/src/routes.test.ts").write_text("test('each route matches its paths', () => {});\n")
        (root / "crates/x/src").mkdir(parents=True)
        (root / "crates/x/src/lib.rs").write_text(
            "#[test]\nfn a_real_test() {}\n\n"
            "#[tokio::test]\n#[ignore = \"slow\"]\nasync fn an_ignored_test() {}\n\n"
            "// #[test]\n// fn commented_out() {}\n\n"
            "fn not_a_test() {}\n")
        self._checks = {"app.live.api", "16.rec.failclosed"}


TABLE = "| Feature | Answer | Salsa |\n|---|---|---|\n{}\n"


class ParityTest(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.world = FakeWorld(Path(self.dir.name))

    def tearDown(self):
        self.dir.cleanup()

    def run_rows(self, *lines: str):
        return parity.check(TABLE.format("\n".join(lines)), self.world)

    def test_has_rows_that_name_real_tests_pass(self):
        faults, _, counts = self.run_rows(
            "| Users | has | Off: `e2e:app-users.spec.ts:turns a user off` |",
            "| Own page | **has** | `e2e:app-users.spec.ts:a person's own page` |",
            "| Desktops | has | `e2e:app-users.spec.ts:desktop opens` |",
            "| Routes | has | `unit:web/app/src/routes.test.ts:each route` and `rust:a_real_test` |",
            "| Live | has | `check:app.live.api`, `check:16.rec.failclosed` |")
        self.assertEqual(faults, [])
        self.assertEqual(counts["has"], 5)

    def test_a_has_row_that_names_no_test_fails(self):
        faults, _, _ = self.run_rows("| Users | has | Salsa has it, believe me |",
                                     "| Groups | has | only `item:open-one` |")
        self.assertEqual(len(faults), 2)
        self.assertTrue(all("names no test" in f for f in faults), faults)

    def test_a_has_row_that_names_a_missing_test_fails(self):
        faults, _, _ = self.run_rows(
            "| A | has | `e2e:app-users.spec.ts:turns a user on` |",
            "| B | has | `e2e:app-gone.spec.ts:anything` |",
            "| C | has | `unit:web/app/src/routes.test.ts:no such title` |",
            "| D | has | `rust:no_such_test` |",
            "| E | has | `rust:an_ignored_test` |",
            "| F | has | `rust:commented_out` |",
            "| G | has | `rust:not_a_test` |",
            "| H | has | `check:app.no-such-line` |",
            "| I | has | `e2e:app-users.spec.ts` |",
            "| J | has | `e2e:app-users.spec.ts:a skipped test` |",
            "| K | has | `e2e:app-users.spec.ts:a test to fix` |")
        self.assertEqual(len(faults), 11, faults)
        self.assertIn("is #[ignore]d", faults[4])
        self.assertTrue(all("is skipped" in f for f in faults[9:]), faults[9:])

    def test_item_rows_name_an_item_as_one_is_written(self):
        faults, notes, _ = self.run_rows("| Groups | item | `item:open-one` |",
                                         "| Issue | item | `item:#151` |",
                                         "| Typo | item | `item:No such item` |",
                                         "| Zero | item | `item:#0` |",
                                         "| Word | item | `item:soon` |",
                                         "| None | item | someone will do it |")
        self.assertEqual(len(faults), 4, faults)
        self.assertTrue(all("names no item" in f for f in faults), faults)
        self.assertEqual(notes, [])

    def test_not_planned_rows_say_why_and_answers_are_three(self):
        faults, _, counts = self.run_rows("| Telnet | not planned | No one asks for it; SSH covers it. |",
                                          "| Kubernetes | not planned | |",
                                          "| Maybe | perhaps | `rust:a_real_test` |")
        self.assertEqual(counts["not planned"], 2)
        self.assertEqual(len(faults), 2, faults)
        self.assertIn("doesn't say why", faults[0])
        self.assertIn("isn't one of", faults[1])

    def test_every_reference_is_checked_whatever_the_answer(self):
        faults, _, _ = self.run_rows("| Telnet | not planned | A viewer is read-only (`rust:no_such_test`). |",
                                     "| Audio | has | `rust:a_real_test`; off per target is `item:no such item`'s |",
                                     "| Zoom | item | `item:open-one`; RDP has it: `check:app.no-such-line` |")
        self.assertEqual(len(faults), 3, faults)

    def test_the_real_table_reads(self):
        """The table in the docs has rows of every answer (the check itself runs it against the repo)."""
        text = (parity.ROOT / "docs/guacamole-parity.md").read_text()
        rows = parity.rows(text)
        answers = {c[1].strip("*").strip().lower() for _, c in rows}
        self.assertTrue(set(parity.ANSWERS) <= answers, answers)

    def test_the_real_table_covers_what_the_item_names(self):
        """Each feature the table is to cover has a section with rows, or a row, and the README links
        the table."""
        text = (parity.ROOT / "docs/guacamole-parity.md").read_text()
        feature_rows = {n: cells for n, cells in parity.rows(text)}
        sections, heading = {}, ""
        for n, line in enumerate(text.splitlines(), 1):
            if line.startswith("#"):
                heading = line.lstrip("#").strip().lower()
            elif n in feature_rows:
                sections.setdefault(heading, []).append(feature_rows[n][0].lower())
        for wanted in ("signing in", "home", "connections and connection groups", "ssh", "vnc", "rdp",
                       "telnet and kubernetes", "users, user groups and permissions", "sharing profiles",
                       "active sessions", "history", "the menu inside a session (ctrl+alt+shift)",
                       "recordings and their playback", "preferences and languages"):
            self.assertTrue(sections.get(wanted), f"no rows under a heading {wanted!r}")
        features = " ".join(" ".join(cells) for cells in sections.values())
        for wanted in ("guacamole-auth-", "recent connections", "clipboard", "on-screen keyboard",
                       "file transfer", "zoom", "input method", "playback speed", "display language",
                       "sharing profile", "kill sessions"):
            self.assertIn(wanted, features, f"no row for {wanted!r}")
        readme = (parity.ROOT / "README.md").read_text()
        self.assertIn("(docs/guacamole-parity.md)", readme)


class Glance(unittest.TestCase):
    """The table's "At a glance" block is its rows, counted."""

    TEXT = ("# T\n\n<!-- glance:begin -->\n<!-- glance:end -->\n\n## Signing in\n\n| Feature | Answer | Salsa |\n|---|---|---|\n"
            "| A | has | `rust:a_real_test` |\n| B | not planned | Salsa keeps no passwords at all. |\n\n"
            "## Connections\n\n### SSH (and its keys)\n\n| Feature | Answer | Salsa |\n|---|---|---|\n"
            "| C | has | `rust:a_real_test` |\n| D | has | `rust:a_real_test` |\n| E | item | `item:#7` |\n")

    def test_each_section_is_counted_by_answer(self):
        self.assertEqual(parity.sections(self.TEXT),
                         [("Signing in", {"has": 1, "item": 0, "not planned": 1}), ("SSH (and its keys)", {"has": 2, "item": 1, "not planned": 0})])
        self.assertEqual(parity.render_glance(self.TEXT).splitlines()[2:], [
            "| [Signing in](#signing-in) | 2 | 1 | 0 | 1 | `█████░░░░░` 50 % |",
            "| [SSH (and its keys)](#ssh-and-its-keys) | 3 | 2 | 1 | 0 | `███████░░░` 67 % |",
            "| **All of it** | **5** | **3** | **1** | **1** | `██████░░░░` 60 % |"])

    def test_a_block_that_isnt_the_rows_count_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            world = FakeWorld(Path(tmp))
            # Empty, it isn't the count; written, it is, and its own rows are no features.
            faults, _, counts = parity.check(self.TEXT, world)
            self.assertEqual(len(faults), 1)
            self.assertIn("At a glance", faults[0])
            written = parity.with_glance(self.TEXT)
            self.assertEqual(parity.check(written, world)[0], [])
            self.assertEqual(parity.check(written, world)[2], counts)
            # A row that changes its answer without the block following it fails.
            moved = written.replace("| E | item | `item:#7` |", "| E | has | `rust:a_real_test` |")
            self.assertEqual(len(parity.check(moved, world)[0]), 1)
            # One mark alone is a fault; a table with no block is as it was.
            self.assertIn("once each", parity.check(written.replace(parity.GLANCE_END, ""), world)[0][-1])
            plain = self.TEXT.replace(parity.GLANCE_BEGIN + "\n" + parity.GLANCE_END + "\n", "")
            self.assertEqual(parity.check(plain, world)[0], [])

    def test_the_real_table_has_its_block(self):
        text = (parity.ROOT / "docs/guacamole-parity.md").read_text()
        self.assertIn(parity.GLANCE_BEGIN, text)
        self.assertIsNone(parity.glance_fault(text))


if __name__ == "__main__":
    unittest.main()
