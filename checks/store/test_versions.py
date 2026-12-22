"""versions.py's own tests: each kind of version written by number after NUMBERED is a fault,
named with what to write instead; those up to NUMBERED and those asked for by name are not."""

import importlib.util
import re
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("versions", HERE / "versions.py")
versions = importlib.util.module_from_spec(spec)
spec.loader.exec_module(versions)

STORE = (versions.ROOT / versions.STORE).read_text()
NUMBERED, NAMED = versions.names(STORE)
TEST = "crates/salsa-control/src/things.rs"
GATE = "checks/things/check.py"


def tree(**more: str) -> dict[str, str]:
    files = {versions.STORE: STORE}
    files.update({path.replace("__", "/"): text for path, text in more.items()})
    return files


class Versions(unittest.TestCase):
    def test_the_checkout_writes_none(self):
        self.assertEqual(versions.main([]), 0)
        self.assertIn("recordings", NAMED)

    def test_the_lines_that_write_a_later_version_by_number(self):
        n = NUMBERED + 1
        lines = [
            f'store.execute_batch("DROP TABLE x; PRAGMA user_version = {n}").unwrap();',
            f'crate::db::Backend::Postgres => "UPDATE salsa_schema SET version = {n}",',
            f"for step in MIGRATIONS[..{n}].iter() {{",
            f"crate::store::sqlite_at(&conn, {n});",
            f"store.set_version({n}).unwrap();",
            f"assert_eq!(store.version().unwrap(), {n});",
            f'"{{}} has schema version {n}; this salsa knows {{SCHEMA_VERSION}}"',
        ]
        for line in lines:
            with self.subTest(line):
                found = versions.faults(tree(**{TEST.replace("/", "__"): f"fn t() {{\n    {line}\n}}\n"}))
                self.assertEqual(len(found), 1, found)
                self.assertIn(f"{TEST}:2: store version {n} by number", found[0])
                # The fault says what to write: the migration's name, which is n's.
                self.assertIn(f'store::version_of("{NAMED[0]}")', found[0])
                self.assertIn(f"schema_version.py --of {NAMED[0]}", found[0])

    def test_a_gate_line_too(self):
        n = NUMBERED + 1
        found = versions.faults(tree(**{GATE.replace("/", "__"): f'c.execute("PRAGMA user_version = {n}")\n'}))
        self.assertEqual(len(found), 1, found)
        self.assertIn(f"{GATE}:1: store version {n} by number", found[0])

    def test_a_version_past_every_migration_says_so(self):
        n = NUMBERED + len(NAMED) + 1
        found = versions.faults(tree(**{TEST.replace("/", "__"): f"PRAGMA user_version = {n}\n"}))
        self.assertEqual(len(found), 1, found)
        self.assertIn("SCHEMA_VERSION + 1", found[0])

    def test_the_old_ones_and_those_by_name_are_none(self):
        text = "\n".join([
            f"PRAGMA user_version = {NUMBERED};",
            "crate::store::sqlite_at(&conn, 9);",
            "store.set_version(41).unwrap();",
            'store.set_version(version_of("recordings") - 1).unwrap();',
            'format!("PRAGMA user_version = {}", SCHEMA_VERSION + 1)',
            "has schema version 10; this salsa knows",
        ])
        self.assertEqual(versions.faults(tree(**{TEST.replace("/", "__"): text, GATE.replace("/", "__"): text})), [])

    def test_a_migration_numbered_after_numbered(self):
        n = NUMBERED + 2
        found = versions.faults(tree(**{"crates__salsa-control__src__store__postgres.rs": f"const SCHEMA_V{n}: &str = \"\";\n"}))
        self.assertEqual(len(found), 1, found)
        self.assertIn(f"a migration named by its number, SCHEMA_V{n}", found[0])
        # Outside crates/ the name is only words: the gate lines don't name the constants.
        self.assertEqual(versions.faults(tree(**{GATE.replace("/", "__"): f"# SCHEMA_V{n}\n"})), [])

    def test_a_named_migration_that_writes_a_version(self):
        for line in ("PRAGMA user_version = 3;", "UPDATE salsa_schema SET version = 3;"):
            with self.subTest(line):
                path = versions.MIGRATIONS_DIR + "things.sql"
                found = versions.faults(tree(**{path.replace("/", "__"): f"CREATE TABLE t (x);\n{line}\n"}))
                self.assertEqual(len(found), 1, found)
                self.assertIn(f"{path}:2: a migration writes its own version", found[0])

    def test_a_store_rs_it_can_t_read_is_refused(self):
        for broken in (STORE.replace("const NUMBERED", "const OLD"), re.sub(r"const MIGRATIONS", "const STEPS", STORE)):
            with self.assertRaises(ValueError):
                versions.faults({versions.STORE: broken})

    def test_paths_are_what_it_reads(self):
        paths = versions.tracked(versions.ROOT)
        self.assertIn(versions.STORE, paths)
        self.assertIn("checks/store/gate.sh", paths)
        self.assertIn(versions.MIGRATIONS_DIR + "recordings.sql", paths)
        self.assertNotIn("checks/store/versions.py", paths)
        self.assertFalse([p for p in paths if p.startswith("crates/") and not p.endswith((".rs", ".sql"))])


if __name__ == "__main__":
    unittest.main()
