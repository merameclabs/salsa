"""rolling.py's own tests: a migration after ROLLING_AFTER that breaks the salsa before it fails,
saying the rule, unless it says since when no salsa reads what it removes; one that only adds
passes."""

import importlib.util
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("rolling", HERE / "rolling.py")
rolling = importlib.util.module_from_spec(spec)
spec.loader.exec_module(rolling)

STORE = (rolling.ROOT / rolling.STORE).read_text()
AFTER, NAMED = rolling.names(STORE)


def tree(sql: str, postgres: str | None = None) -> dict[str, str]:
    """The checkout's store.rs with one migration more, `widgets`, whose halves are `sql` and
    `postgres` (by default the same)."""
    store = STORE.replace(f'    migration!("{NAMED[-1]}"),\n',
                          f'    migration!("{NAMED[-1]}"),\n    migration!("widgets"),\n', 1)
    return {
        rolling.STORE: store,
        f"{rolling.DIR}widgets.sql": sql,
        f"{rolling.DIR}widgets.postgres.sql": sql if postgres is None else postgres,
    }


def said(sql: str, postgres: str | None = None) -> list[str]:
    return rolling.faults(tree(sql, postgres))


class Rolling(unittest.TestCase):
    def test_the_checkout_keeps_the_rule(self):
        self.assertEqual(rolling.main([]), 0)
        self.assertIn(AFTER, NAMED)

    def test_a_migration_that_adds_passes(self):
        self.assertEqual(said(
            "-- Widgets.\n"
            "CREATE TABLE IF NOT EXISTS widgets (id TEXT PRIMARY KEY NOT NULL, n INTEGER NOT NULL);\n"
            "CREATE UNIQUE INDEX IF NOT EXISTS widgets_n ON widgets (n);\n"
            "CREATE INDEX IF NOT EXISTS targets_widget ON targets (name);\n"
            "ALTER TABLE targets ADD COLUMN widget TEXT;\n"
            "ALTER TABLE targets ADD COLUMN widgets INTEGER NOT NULL DEFAULT 0;\n"
            "UPDATE targets SET widgets = 1 WHERE name = 'a; DROP TABLE targets';\n"
            "DROP TRIGGER IF EXISTS widgets_changes ON targets;\n"
            "CREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN DROP TABLE x; END $$;\n"
            "ALTER TABLE targets DROP CONSTRAINT targets_widget;\n"), [])

    def test_a_column_the_older_salsa_reads_dropped_fails_and_says_the_rule(self):
        found = said("ALTER TABLE targets DROP COLUMN host;\n")
        self.assertEqual(len(found), 2, found)
        self.assertIn("drops the column targets.host", found[0])
        self.assertIn("the salsa before it may read it", found[0])
        self.assertIn("-- removes what no salsa since NAME reads", found[0])
        self.assertIn("Bumps the store's schema", found[0])

    def test_each_kind_of_break(self):
        for sql, what in [
            ("DROP TABLE IF EXISTS run_nodes", "drops the table run_nodes"),
            ("DROP INDEX targets_by_owner", "drops the index targets_by_owner"),
            ("ALTER TABLE targets RENAME TO hosts", "renames targets"),
            ("ALTER TABLE targets RENAME COLUMN host TO address", "renames targets"),
            ("ALTER TABLE targets DROP host", "drops the column targets.host"),
            ("ALTER TABLE targets ALTER COLUMN port TYPE TEXT", "changes the column targets.port"),
            ("ALTER TABLE targets ALTER port SET NOT NULL", "changes the column targets.port"),
            ("ALTER TABLE targets ALTER COLUMN port DROP DEFAULT", "changes the column targets.port"),
            ("ALTER TABLE targets ADD COLUMN widget TEXT NOT NULL", "adds the column targets.widget NOT NULL"),
            ("CREATE UNIQUE INDEX targets_host ON targets (host)", "makes the unique index targets_host on targets"),
        ]:
            with self.subTest(sql):
                found = said(f"{sql};\n", "")
                self.assertEqual(len(found), 1, found)
                self.assertIn(what, found[0])

    def test_each_way_of_writing_a_break(self):
        """Quoted names, a schema, Postgres's ONLY, CONCURRENTLY, and several actions in one ALTER
        TABLE: each still names what breaks the older salsa."""
        for sql, whats in [
            ('ALTER TABLE "targets" DROP COLUMN "host"', ["drops the column targets.host"]),
            ("ALTER TABLE `targets` DROP COLUMN [host]", ["drops the column targets.host"]),
            ('DROP TABLE "run_nodes"', ["drops the table run_nodes"]),
            ("ALTER TABLE public.targets DROP COLUMN host", ["drops the column targets.host"]),
            ("ALTER TABLE ONLY targets DROP COLUMN host", ["drops the column targets.host"]),
            ("ALTER TABLE IF EXISTS ONLY public.targets ALTER COLUMN port TYPE TEXT",
             ["changes the column targets.port"]),
            ("DROP INDEX CONCURRENTLY IF EXISTS public.targets_by_owner", ["drops the index targets_by_owner"]),
            ("ALTER TABLE targets ADD COLUMN widget TEXT, DROP COLUMN host, "
             "ADD COLUMN cost NUMERIC(10, 2) NOT NULL",
             ["drops the column targets.host", "adds the column targets.cost NOT NULL"]),
            ("ALTER TABLE targets ADD CONSTRAINT targets_host UNIQUE (host)",
             ["adds a UNIQUE constraint to targets"]),
            ("ALTER TABLE targets ADD UNIQUE (host)", ["adds a UNIQUE constraint to targets"]),
            ("ALTER TABLE targets ADD CONSTRAINT port_range CHECK (port > 0)",
             ["adds a CHECK constraint to targets"]),
            ("ALTER TABLE targets ADD FOREIGN KEY (owner) REFERENCES users (id)",
             ["adds a FOREIGN KEY constraint to targets"]),
            ("CREATE UNIQUE INDEX CONCURRENTLY ON ONLY public.targets (host)",
             ["makes the unique index (unnamed) on targets"]),
        ]:
            with self.subTest(sql):
                found = said(f"{sql};\n", "")
                self.assertEqual(len(found), len(whats), found)
                for f, what in zip(found, whats):
                    self.assertIn(what, f)

    def test_a_constraint_on_a_table_it_makes_passes(self):
        self.assertEqual(said(
            'CREATE TABLE "widgets" (id TEXT NOT NULL, n INTEGER);\n'
            "ALTER TABLE ONLY widgets ADD CONSTRAINT widgets_id PRIMARY KEY (id), ADD UNIQUE (n);\n"
            "ALTER TABLE targets ADD COLUMN \"widget\" TEXT, ADD COLUMN n INTEGER NOT NULL DEFAULT 0;\n"), [])

    def test_a_removal_that_says_since_when_passes(self):
        header = f"-- removes what no salsa since {AFTER} reads\n"
        self.assertEqual(said(header + "-- run_nodes went in run_heads.\nDROP TABLE run_nodes;\n"), [])

    def test_the_line_said_wrong_fails(self):
        removal = "DROP TABLE run_nodes;\n"
        found = said("-- removes what no salsa since widgets reads\n" + removal)
        self.assertTrue(found and all("is no migration before it" in f for f in found), found)
        found = said("-- removes what no salsa since gadgets reads\n" + removal)
        self.assertTrue(found and all("is no migration before it" in f for f in found), found)
        found = said(f"-- removes what no salsa since {AFTER} reads\nCREATE TABLE w (a);\n")
        self.assertTrue(found and all("removes nothing" in f for f in found), found)
        found = said(f"-- removes what no salsa since {AFTER} reads\n" + removal, removal)
        self.assertTrue(any("different things on their first line" in f for f in found), found)
        self.assertTrue(any("widgets.postgres.sql: the migration widgets drops the table run_nodes" in f
                            for f in found), found)

    def test_those_before_rolling_after_are_history(self):
        files = tree("")
        files[f"{rolling.DIR}{AFTER}.sql"] = "DROP TABLE targets;\n"
        self.assertEqual(rolling.faults(files), [])


if __name__ == "__main__":
    unittest.main()
