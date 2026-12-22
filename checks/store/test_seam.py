"""seam.py's own tests: each rule fails on the fault it names, and passes on the checkout."""

import importlib.util
import re
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("seam", HERE / "seam.py")
seam = importlib.util.module_from_spec(spec)
spec.loader.exec_module(seam)

STORE = (seam.ROOT / seam.STORE).read_text()
POSTGRES = (seam.ROOT / seam.POSTGRES).read_text()


def files(**more: str) -> dict[str, str]:
    """A tree that holds the rule: the exceptions as they are, and `more`."""
    base = {path: "use rusqlite::Connection;\n" for path in seam.EXCEPTIONS if path.endswith(".rs")}
    base["crates/salsa/Cargo.toml"] = "[dev-dependencies]\nrusqlite.workspace = true\n"
    base[seam.MANIFEST] = "[dependencies]\npostgres-protocol.workspace = true\nrusqlite.workspace = true\n"
    base[seam.SEAM + "sqlite.rs"] = "use rusqlite::OpenFlags;\n"
    base[seam.SEAM + "pg.rs"] = "use postgres_protocol::message::frontend;\n"
    base.update({path.replace("__", "/"): text for path, text in more.items()})
    return base


class Seam(unittest.TestCase):
    def test_the_checkout_holds_both_rules(self):
        self.assertEqual(seam.main([]), 0)

    def test_a_tree_that_holds_the_rule_has_no_fault(self):
        self.assertEqual(seam.seam_faults(files()), [])

    def test_a_store_module_that_names_rusqlite_is_a_fault(self):
        faults = seam.seam_faults(files(**{"crates__salsa-control__src__runs.rs": "fn f() {}\nuse rusqlite::params;\n"}))
        self.assertEqual(len(faults), 1)
        self.assertIn("crates/salsa-control/src/runs.rs:2: names a store's client outside the seam", faults[0])
        self.assertIn("crate::db", faults[0])

    def test_another_crate_that_names_either_client_is_a_fault(self):
        for line in ("let c = rusqlite::Connection::open(p)?;", "use postgres_protocol::message::backend;",
                     'postgres-protocol = "0.6"', "rusqlite.workspace = true"):
            for path in ("crates__salsa-edge__src__db.rs", "crates__salsa-edge__Cargo.toml"):
                faults = seam.seam_faults(files(**{path: line + "\n"}))
                self.assertEqual(len(faults), 1, (path, line))

    def test_the_seams_crate_declares_the_clients_and_nothing_more_of_them(self):
        manifest = "postgres-protocol.workspace = true\nrusqlite.workspace = true\nrusqlite = { path = \"x\" }\n"
        faults = seam.seam_faults(files(**{"crates__salsa-control__Cargo.toml": manifest}))
        self.assertEqual(len(faults), 1)
        self.assertIn("Cargo.toml:3", faults[0])

    def test_an_exception_may_name_rusqlite_and_not_the_postgres_client(self):
        faults = seam.seam_faults(files(**{"crates__salsa__tests__targets.rs": "use postgres_protocol::x;\nuse rusqlite::y;\n"}))
        self.assertEqual(len(faults), 1)
        self.assertIn("targets.rs:1", faults[0])

    def test_an_exception_that_names_it_no_longer_is_a_fault(self):
        faults = seam.seam_faults(files(**{"crates__salsa__tests__targets.rs": "fn main() {}\n"}))
        self.assertEqual(len(faults), 1)
        self.assertIn("take it off seam.py's EXCEPTIONS", faults[0])

    def test_the_checkouts_migrations_are_for_both_stores(self):
        self.assertEqual(seam.migration_faults(STORE, POSTGRES, set(seam.tracked(seam.ROOT))), [])
        self.assertEqual(seam.versions(STORE)[-1], "client_updates")

    def with_sqlite(self, entry: str, store: str = STORE) -> str:
        """store.rs with `entry` listed last in its `MIGRATIONS`."""
        out = re.sub(r"(const MIGRATIONS: &\[&str\] = &\[.*?)(\n\];)", rf"\1\n    {entry},\2", store, count=1, flags=re.S)
        assert out != store
        return out

    def with_pg(self, entry: str, postgres: str = POSTGRES) -> str:
        """postgres.rs with `entry` listed last in its `MIGRATIONS`."""
        out = re.sub(r"(BASELINE_VERSION\] =\s*\[.*?)(\n\];)", rf"\1\n    {entry},\2", postgres, count=1, flags=re.S)
        assert out != postgres
        return out

    FILES = set(seam.tracked(seam.ROOT)) | {f"{seam.MIGRATIONS_DIR}{n}" for n in ("things.sql", "things.postgres.sql")}

    def test_a_migration_for_sqlite_only_is_a_fault(self):
        store = self.with_sqlite('migration!("things")')
        self.assertEqual(seam.versions(store)[-1], "things")
        faults = seam.migration_faults(store, POSTGRES, self.FILES)
        self.assertEqual(len(faults), 1, faults)
        self.assertIn("a migration exists for one store only: no Postgres half of version 'things'", faults[0])

    def test_a_migration_for_both_is_none(self):
        store = self.with_sqlite('migration!("things")')
        both = self.with_pg('migration!("things", postgres)')
        self.assertEqual(seam.migration_faults(store, both, self.FILES), [])
        self.assertEqual(seam.migration_faults(store, both), [])
        # Listed, and a half's file not there.
        faults = seam.migration_faults(store, both, self.FILES - {f"{seam.MIGRATIONS_DIR}things.postgres.sql"})
        self.assertEqual(len(faults), 1, faults)
        self.assertIn("things.postgres.sql: no such file", faults[0])

    def test_two_branches_migrations_kept_both_are_none_in_the_same_order(self):
        files = self.FILES | {f"{seam.MIGRATIONS_DIR}{n}" for n in ("others.sql", "others.postgres.sql")}
        store = self.with_sqlite('migration!("others")', self.with_sqlite('migration!("things")'))
        both = self.with_pg('migration!("others", postgres)', self.with_pg('migration!("things", postgres)'))
        self.assertEqual(seam.migration_faults(store, both, files), [])
        crossed = self.with_pg('migration!("things", postgres)', self.with_pg('migration!("others", postgres)'))
        faults = seam.migration_faults(store, crossed, files)
        self.assertEqual(len(faults), 1, faults)
        self.assertIn("it lists", faults[0])

    def test_a_migration_for_postgres_only_is_a_fault(self):
        only = self.with_pg('migration!("things", postgres)')
        faults = seam.migration_faults(STORE, only, self.FILES)
        self.assertEqual(len(faults), 1, faults)
        self.assertIn("a Postgres migration with no SQLite half: 'things'", faults[0])

    def test_a_migration_numbered_after_numbered_is_a_fault(self):
        n = len(seam.versions(STORE)) + 1
        store = self.with_sqlite(f"SCHEMA_V{n}")
        pg = self.with_pg(f"SCHEMA_V{n}") + f'\nconst SCHEMA_V{n}: &str = "";\n'
        faults = seam.migration_faults(store, pg)
        self.assertEqual(len(faults), 1, faults)
        self.assertIn(f"MIGRATIONS lists SCHEMA_V{n} at {n}, after NUMBERED", faults[0])
        self.assertIn('migration!("NAME")', faults[0])

    def test_the_length_must_stay_tied_by_its_type(self):
        loose = POSTGRES.replace("[&str; super::MIGRATIONS.len() - BASELINE_VERSION]", "[&str; 0]")
        faults = seam.migration_faults(STORE, loose)
        self.assertEqual(len(faults), 1)
        self.assertIn("by its type", faults[0])
        self.assertIn("no `pub(crate) const BASELINE_VERSION", seam.migration_faults(STORE, "")[0])
        self.assertIn("no `const MIGRATIONS", seam.migration_faults("", POSTGRES)[0])
        self.assertIn("no `pub(crate) const NUMBERED", seam.migration_faults(STORE.replace("NUMBERED", "OLD"), POSTGRES)[0])


if __name__ == "__main__":
    unittest.main()
