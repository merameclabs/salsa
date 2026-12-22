"""tools/checks/schema_version.py: the store's version and tables read from store.rs and the named
migrations' SQL, a migration's version asked for by its name, and a store.rs in another shape
refused."""

import json
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import schema_version  # noqa: E402

HELPER = Path(schema_version.__file__)
TEXT = schema_version.STORE.read_text()
FOLDER = schema_version.migrations_dir(schema_version.STORE)
NUMBERED = int(re.search(r"const NUMBERED: usize = (\d+);", TEXT)[1])


def added(text: str, name: str) -> str:
    """store.rs with `migration!("NAME")` listed last."""
    out = re.sub(r"(const MIGRATIONS: &\[&str\] = &\[.*?)(\n\];)", rf'\1\n    migration!("{name}"),\2', text,
                 count=1, flags=re.S)
    assert out != text
    return out


class SchemaVersion(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.dir)
        self.folder = self.dir / "store" / "migrations"
        shutil.copytree(FOLDER, self.folder)

    def write(self, text: str) -> Path:
        store = self.dir / "store.rs"
        store.write_text(text)
        return store

    def test_the_store_s_own(self):
        n = len(re.findall(r"\bSCHEMA_V\d+\b|migration!\(\"", re.search(r"const MIGRATIONS: &\[&str\] = &\[(.*?)\n\];",
                                                                        TEXT, re.S)[1]))
        self.assertEqual(schema_version.version(TEXT), n)
        self.assertGreater(n, NUMBERED)
        out = subprocess.run([sys.executable, "-I", HELPER], capture_output=True, text=True, check=True)
        self.assertEqual(out.stdout, f"{n}\n")

    def test_a_migration_added_is_the_next_version_by_its_place(self):
        n = schema_version.version(TEXT)
        (self.folder / "things.sql").write_text("-- what it adds\nCREATE TABLE IF NOT EXISTS things (y);\n")
        bumped = added(TEXT, "things")
        self.assertEqual(schema_version.version(bumped, self.folder), n + 1)
        self.assertEqual(schema_version.version_of(bumped, "things", self.folder), n + 1)
        self.assertEqual(schema_version.tables(bumped, self.folder), sorted([*schema_version.tables(TEXT), "things"]))
        (self.folder / "things.sql").write_text("DROP TABLE IF EXISTS audit;\n")
        self.assertNotIn("audit", schema_version.tables(bumped, self.folder))
        # And through the command, on that store.rs.
        store = self.write(bumped)
        for args, want in ((["--of", "things"], f"{n + 1}"), ([], f"{n + 1}")):
            out = subprocess.run([sys.executable, "-I", HELPER, *args, store], capture_output=True, text=True, check=True)
            self.assertEqual(out.stdout, want + "\n", args)

    def test_a_named_migration_s_version(self):
        self.assertEqual(schema_version.version_of(TEXT, "recordings"), 46)
        out = subprocess.run([sys.executable, "-I", HELPER, "--of", "recordings"], capture_output=True, text=True,
                             check=True)
        self.assertEqual(out.stdout, "46\n")
        out = subprocess.run([sys.executable, "-I", HELPER, "--of", "no-such"], capture_output=True, text=True)
        self.assertEqual((out.returncode, out.stdout), (1, ""))
        self.assertIn("lists no migration 'no-such'", out.stderr)
        out = subprocess.run([sys.executable, "-I", HELPER, "--of"], capture_output=True, text=True)
        self.assertEqual(out.returncode, 2)

    def test_the_tables(self):
        listed = schema_version.tables(TEXT)
        self.assertEqual(listed, sorted(set(listed)))
        self.assertTrue({"targets", "users", "audit", "kills", "recordings"} <= set(listed), listed)
        out = subprocess.run([sys.executable, "-I", HELPER, "--tables"], capture_output=True, text=True, check=True)
        self.assertEqual(json.loads(out.stdout), listed)

    def test_other_shapes_fail(self):
        n = NUMBERED
        (self.folder / "writes.sql").write_text("CREATE TABLE w (y);\nPRAGMA user_version = 99;\n")
        cases = {
            "SCHEMA_VERSION is no longer": TEXT.replace("MIGRATIONS.len() as i64", f"{n}"),
            "want SCHEMA_V1 to": TEXT.replace(f"SCHEMA_V{n},", f"SCHEMA_V{n + 1},"),
            "(NUMBERED)": TEXT.replace(f"NUMBERED: usize = {n};", f"NUMBERED: usize = {n + 1};"),
            f"sets user_version to ['{n - 1}']": TEXT.replace(
                f"PRAGMA user_version = {n};", f"PRAGMA user_version = {n - 1};"
            ),
            "a migration there is `migration!(\"NAME\")`": added(TEXT, "x").replace('migration!("x")', f"SCHEMA_V{n + 9}"),
            'migration!("gone") has no': added(TEXT, "gone"),
            "writes user_version: the runner writes": added(TEXT, "writes"),
            "no `const NUMBERED": TEXT.replace("const NUMBERED", "const OLD"),
            "no `const MIGRATIONS": TEXT.replace("const MIGRATIONS", "const STEPS"),
        }
        for want, text in cases.items():
            with self.subTest(want), self.assertRaisesRegex(ValueError, re.escape(want)):
                schema_version.version(text, self.folder)
        bad = self.write(cases["want SCHEMA_V1 to"])
        out = subprocess.run([sys.executable, "-I", HELPER, bad], capture_output=True, text=True)
        self.assertEqual((out.returncode, out.stdout), (1, ""))
        self.assertIn("want SCHEMA_V1 to", out.stderr)


if __name__ == "__main__":
    unittest.main()
