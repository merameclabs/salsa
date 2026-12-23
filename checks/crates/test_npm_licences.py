"""npm-licences.py's own tests: SPDX expressions, and lockfiles that must fail.

    python3 -m unittest discover -s checks/crates -p 'test_*.py'
"""

from __future__ import annotations

import importlib.util
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("npm_licences", HERE / "npm-licences.py")
assert spec is not None and spec.loader is not None
npm_licences = importlib.util.module_from_spec(spec)
spec.loader.exec_module(npm_licences)

ALLOW = {"MIT", "Apache-2.0", "MPL-2.0", "Apache-2.0 WITH LLVM-exception"}
RUNTIME = {"MIT", "Apache-2.0"}


def lock(**packages: dict) -> dict:
    return {"lockfileVersion": 3, "packages": {"": {"name": "root"}, **packages}}


class Expressions(unittest.TestCase):
    def ok(self, expression: str) -> bool:
        return npm_licences.allowed(expression, ALLOW)

    def test_one_licence(self) -> None:
        self.assertTrue(self.ok("MIT"))
        self.assertFalse(self.ok("GPL-3.0-only"))

    def test_spelling_is_exact(self) -> None:
        self.assertFalse(self.ok("mit"))
        self.assertFalse(self.ok("MIT+"))
        self.assertFalse(self.ok("Apache-2.0-or-later"))

    def test_or_needs_one(self) -> None:
        self.assertTrue(self.ok("GPL-3.0-only OR MIT"))
        self.assertTrue(self.ok("(MIT OR GPL-3.0-only)"))
        self.assertFalse(self.ok("GPL-2.0-only OR GPL-3.0-only"))

    def test_and_needs_all(self) -> None:
        self.assertTrue(self.ok("MIT AND Apache-2.0"))
        self.assertFalse(self.ok("MIT AND GPL-3.0-only"))
        self.assertFalse(self.ok("GPL-3.0-only AND MIT"))

    def test_and_binds_tighter_than_or(self) -> None:
        self.assertTrue(self.ok("MIT OR GPL-3.0-only AND LGPL-3.0-only"))
        self.assertFalse(self.ok("(MIT OR GPL-3.0-only) AND LGPL-3.0-only"))
        self.assertTrue(self.ok("GPL-3.0-only AND LGPL-3.0-only OR MIT"))
        self.assertTrue(self.ok("(MIT OR GPL-3.0-only) AND (Apache-2.0 OR LGPL-3.0-only)"))

    def test_with_is_a_licence_of_its_own(self) -> None:
        self.assertTrue(self.ok("Apache-2.0 WITH LLVM-exception"))
        self.assertFalse(self.ok("MIT WITH LLVM-exception"))
        self.assertFalse(self.ok("GPL-2.0-only WITH Classpath-exception-2.0"))
        self.assertTrue(self.ok("GPL-2.0-only WITH Classpath-exception-2.0 OR MIT"))

    def test_what_is_no_expression(self) -> None:
        for text in ("", "MIT OR", "OR MIT", "(MIT", "MIT)", "MIT Apache-2.0", "MIT WITH", "MIT AND AND MIT",
                     "MIT, Apache-2.0", "SEE LICENSE IN LICENSE.txt", "MIT/Apache-2.0", "()"):
            with self.assertRaises(ValueError, msg=text):
                self.ok(text)

    def test_a_bad_tail_fails_after_a_good_head(self) -> None:
        with self.assertRaises(ValueError):
            self.ok("MIT OR (")


class Lockfiles(unittest.TestCase):
    def problems(self, lockfile: dict) -> list[str]:
        return npm_licences.problems(lockfile, ALLOW, RUNTIME)

    def test_a_lockfile_that_passes(self) -> None:
        self.assertEqual(self.problems(lock(**{
            "node_modules/a": {"version": "1.0.0", "license": "MIT"},
            "node_modules/b": {"version": "1.0.0", "license": "MPL-2.0", "dev": True},
            "node_modules/c": {"version": "1.0.0", "license": "(GPL-3.0-only OR Apache-2.0)"},
        })), [])

    def test_no_licence_fails(self) -> None:
        for package in ({"version": "1.0.0"}, {"version": "1.0.0", "license": ""},
                        {"version": "1.0.0", "license": {"type": "MIT"}}):
            self.assertEqual(self.problems(lock(**{"node_modules/a": {**package, "dev": True}})), ["a 1.0.0: no licence"])

    def test_a_licence_outside_the_list_fails(self) -> None:
        found = self.problems(lock(**{"node_modules/@scope/a": {"version": "2.1.0", "license": "GPL-3.0-only", "dev": True}}))
        self.assertEqual(len(found), 1)
        self.assertIn("@scope/a 2.1.0: GPL-3.0-only", found[0])

    def test_what_is_no_expression_fails(self) -> None:
        found = self.problems(lock(**{"node_modules/a": {"version": "1.0.0", "license": "SEE LICENSE IN LICENSE.md"}}))
        self.assertEqual(len(found), 1)
        self.assertIn("not an SPDX expression", found[0])

    def test_the_runtime_list_is_narrower(self) -> None:
        mpl = {"version": "1.0.0", "license": "MPL-2.0"}
        self.assertEqual(self.problems(lock(**{"node_modules/a": {**mpl, "dev": True}})), [])
        for more in ({}, {"optional": True}, {"peer": True}, {"devOptional": True}):
            found = self.problems(lock(**{"node_modules/a": {**mpl, **more}}))
            self.assertEqual(len(found), 1, more)
            self.assertIn("outside development", found[0])

    def test_a_nested_package_is_read(self) -> None:
        found = self.problems(lock(**{"node_modules/a/node_modules/b": {"version": "3.0.0", "license": "GPL-3.0-only"}}))
        self.assertEqual(len(found), 1)
        self.assertTrue(found[0].startswith("b 3.0.0: "))

    def test_the_lockfiles_own_packages_are_not_read(self) -> None:
        self.assertEqual(self.problems(lock(**{
            "packages/own": {"name": "@own/own", "version": "0.1.0"},
            "node_modules/@own/own": {"resolved": "packages/own", "link": True},
        })), [])

    def test_an_older_lockfile_fails(self) -> None:
        self.assertEqual(len(self.problems({"lockfileVersion": 1, "dependencies": {}})), 1)
        self.assertEqual(len(self.problems({"lockfileVersion": 2, "packages": {}})), 1)


class Command(unittest.TestCase):
    def run_on(self, lockfile: dict) -> subprocess.CompletedProcess:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "package-lock.json"
            path.write_text(json.dumps(lockfile))
            return subprocess.run([sys.executable, "-I", str(HERE / "npm-licences.py"), str(path)],
                                  capture_output=True, text=True)

    def test_a_failing_lockfile_exits_1_and_names_the_package(self) -> None:
        proc = self.run_on(lock(**{
            "node_modules/fine": {"version": "1.0.0", "license": "MIT"},
            "node_modules/copyleft": {"version": "4.5.6", "license": "AGPL-3.0-only", "dev": True},
            "node_modules/unnamed": {"version": "0.0.1"},
        }))
        self.assertEqual(proc.returncode, 1, proc.stdout + proc.stderr)
        self.assertIn("copyleft 4.5.6: AGPL-3.0-only", proc.stderr)
        self.assertIn("unnamed 0.0.1: no licence", proc.stderr)
        self.assertNotIn("fine", proc.stderr)

    def test_a_passing_lockfile_exits_0(self) -> None:
        proc = self.run_on(lock(**{"node_modules/fine": {"version": "1.0.0", "license": "MIT"}}))
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)

    def test_the_repository_reads_deny_toml(self) -> None:
        """deny.toml's list is the one the script takes: what it allows for crates, it allows here."""
        proc = self.run_on(lock(**{"node_modules/a": {"version": "1.0.0", "license": "Unicode-3.0", "dev": True}}))
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)


if __name__ == "__main__":
    unittest.main()
