"""merge-sdk's tests: a repository of its own with Salsa's real spec, gen.py, .gitattributes and
the driver, in which branches add API operations and merge (in a worktree too).

    python3 -m unittest discover -s tools/merge-sdk -p 'test_*.py'
"""

from __future__ import annotations

import copy
import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
SPEC = "api/openapi.json"
PY = "sdk/python/src/salsa_sdk/api.py"
TS = "web/packages/api/src/api.ts"
GEN = "sdk/python/gen.py"
DRIVER = "tools/merge-sdk/merge-sdk"
# An operation a service principal calls (its security names dpop), so both clients get a method.
TEMPLATE = "/me"


def run(cwd: Path, *args: str, check: bool = True) -> subprocess.CompletedProcess[str]:
    r = subprocess.run(args, check=False, cwd=cwd, capture_output=True, text=True)
    if check and r.returncode:
        raise AssertionError(f"{' '.join(args)} exited {r.returncode}:\n{r.stdout}\n{r.stderr}")
    return r


class MergeSdk(unittest.TestCase):
    spec: dict
    shared: Path  # the class's scratch: the repository each test starts from a copy of
    made: dict[tuple[str, bytes], bytes]  # what gen.py wrote, by language and spec (`sdk_gen`)

    @classmethod
    def setUpClass(cls) -> None:
        cls.spec = json.loads((REPO / SPEC).read_text())
        cls.made = {}
        cls.shared = Path(tempfile.mkdtemp(prefix="merge-sdk-test-"))
        cls.addClassCleanup(shutil.rmtree, cls.shared, True)

    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp(prefix="merge-sdk-test-"))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.repo = self.tmp / "repo"
        shutil.copytree(self.base(), self.repo, symlinks=True)

    def base(self) -> Path:
        """The repository every test starts from a copy of, with its first commit: made once.
        A test in which making it failed leaves none, so the next one fails the same way."""
        base = self.shared / "base"
        if not base.exists():
            new = self.shared / "new"
            shutil.rmtree(new, True)
            new.mkdir()
            self.git("init", "-q", "-b", "main", cwd=new)
            self.git("config", "user.email", "test@example.invalid", cwd=new)
            self.git("config", "user.name", "test", cwd=new)
            self.git("config", "commit.gpgsign", "false", cwd=new)
            for p in (GEN, DRIVER, ".gitattributes"):
                (new / p).parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(REPO / p, new / p)
            self.commit(new, self.spec, "base")
            new.rename(base)
        return base

    # ---- helpers -----------------------------------------------------------------------------

    def git(self, *args: str, cwd: Path | None = None, check: bool = True) -> subprocess.CompletedProcess[str]:
        return run(cwd or self.repo, "git", *args, check=check)

    def write_spec(self, where: Path, spec: dict) -> None:
        (where / SPEC).parent.mkdir(parents=True, exist_ok=True)
        (where / SPEC).write_text(json.dumps(spec, indent=2, ensure_ascii=False) + "\n")

    def sdk_gen(self, where: Path) -> None:
        """`just sdk-gen`, as a branch's author runs it before the commit. gen.py runs once for
        each spec the tests commit, and a later commit of the same spec gets that output: the
        tests build the same few branches many times, and that was most of their time. What a
        test asserts is never from here: `sdk_check` and the driver run gen.py themselves."""
        spec = (where / SPEC).read_bytes()
        for out, lang in ((PY, "python"), (TS, "typescript")):
            (where / out).parent.mkdir(parents=True, exist_ok=True)
            if (lang, spec) not in self.made:
                run(where, sys.executable, "-I", GEN, "--lang", lang, SPEC, out)
                self.made[lang, spec] = (where / out).read_bytes()
            (where / out).write_bytes(self.made[lang, spec])

    def sdk_check(self, where: Path) -> None:
        """`just sdk-gen` would write exactly what is there."""
        for out, lang in ((PY, "python"), (TS, "typescript")):
            run(where, sys.executable, "-I", GEN, "--check", "--lang", lang, SPEC, out)

    def commit(self, where: Path, spec: dict, message: str) -> None:
        self.write_spec(where, spec)
        self.sdk_gen(where)
        self.git("add", "-A", cwd=where)
        self.git("commit", "-q", "-m", message, cwd=where)

    def with_operation(self, spec: dict, name: str, at: int | None) -> dict:
        """The spec with a new operation, a copy of TEMPLATE's GET, at position `at` of its paths."""
        spec = copy.deepcopy(spec)
        op = copy.deepcopy(spec["paths"][TEMPLATE])
        for method in op.values():
            if isinstance(method, dict) and "operationId" in method:
                method["operationId"] = f"{name}_{method['operationId']}"
                method["summary"] = f"{name}: {method.get('summary', '')}"
        items = list(spec["paths"].items())
        items.insert(len(items) if at is None else at, (f"/{name}", op))
        spec["paths"] = dict(items)
        return spec

    def branch(self, name: str, spec: dict, start: str = "main") -> None:
        self.git("checkout", "-q", "-b", name, start)
        self.commit(self.repo, spec, name)
        self.git("checkout", "-q", "main")

    def install(self) -> None:
        r = run(self.repo, sys.executable, "-I", DRIVER, "--install")
        self.assertIn("installed", r.stdout)

    def unmerged(self, where: Path) -> list[str]:
        return self.git("diff", "--name-only", "--diff-filter=U", cwd=where).stdout.split()

    def two_operations(self) -> None:
        """Branches a and b each add an operation, apart in the spec: the spec merges as text."""
        self.branch("a", self.with_operation(self.spec, "probe_a", at=1))
        self.branch("b", self.with_operation(self.spec, "probe_b", at=None))

    # ---- tests -------------------------------------------------------------------------------

    def test_without_the_driver_the_clients_conflict(self) -> None:
        """The cost the driver removes: git alone stops on the clients, though the spec merges."""
        self.two_operations()
        self.git("checkout", "-q", "a")
        r = self.git("merge", "--no-edit", "b", check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertNotIn(SPEC, self.unmerged(self.repo))
        self.assertIn(PY, self.unmerged(self.repo))

    def test_two_operations_merge_and_the_clients_are_what_sdk_gen_writes(self) -> None:
        self.install()
        self.two_operations()
        self.git("checkout", "-q", "a")
        r = self.git("merge", "--no-edit", "b", check=False)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("written from the merged api/openapi.json", r.stderr)
        self.assertEqual(self.git("status", "--porcelain").stdout, "")
        self.sdk_check(self.repo)
        py = (self.repo / PY).read_text()
        self.assertTrue("def probe_a_" in py and "def probe_b_" in py, "an operation is missing")

    def test_in_a_worktree_main_merges_into_a_branch(self) -> None:
        """Worktrees share the repository's config: main merged into a branch in one runs the driver."""
        self.install()
        self.two_operations()
        self.git("checkout", "-q", "b")
        self.git("merge", "-q", "--no-edit", "a")  # a merged: main has its operation
        self.git("checkout", "-q", "main")
        self.git("merge", "-q", "--ff-only", "b")
        other = self.tmp / "other"
        root = self.git("rev-list", "--max-parents=0", "main").stdout.strip()
        self.git("worktree", "add", "-q", "-b", "other", str(other), root)
        self.commit(other, self.with_operation(self.spec, "probe_c", at=5), "c")
        r = self.git("merge", "-q", "--no-edit", "main", cwd=other, check=False)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.sdk_check(other)
        for name in ("probe_a", "probe_b", "probe_c"):
            self.assertTrue(f"def {name}_" in (other / PY).read_text(), f"{name} isn't in the Python client")

    def test_a_spec_conflict_still_stops(self) -> None:
        self.install()
        self.branch("a", self.with_operation(self.spec, "probe_a", at=None))
        self.branch("b", self.with_operation(self.spec, "probe_b", at=None))
        self.git("checkout", "-q", "a")
        r = self.git("merge", "--no-edit", "b", check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn(SPEC, self.unmerged(self.repo))
        self.assertIn(PY, self.unmerged(self.repo))
        self.assertIn("api/openapi.json conflicts", r.stderr)
        self.assertTrue("<<<<<<< HEAD" in (self.repo / PY).read_text(), "no conflict markers")
        self.assertTrue(">>>>>>> b" in (self.repo / PY).read_text(), "no conflict markers")

    def test_a_cherry_pick_merges_as_text(self) -> None:
        """A cherry-pick names no other commit to merge with: git's text merge, as before."""
        self.install()
        self.two_operations()
        self.git("checkout", "-q", "a")
        r = self.git("cherry-pick", "b", check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn(PY, self.unmerged(self.repo))
        self.assertIn("not a merge of one other commit", r.stderr)
        self.assertTrue("<<<<<<< HEAD" in (self.repo / PY).read_text(), "no conflict markers")
        self.git("cherry-pick", "--abort")

    def test_a_checkout_without_the_script_merges_as_text(self) -> None:
        self.install()
        self.two_operations()
        self.git("checkout", "-q", "a")
        self.git("rm", "-q", DRIVER)
        self.git("commit", "-q", "-m", "no driver")
        r = self.git("merge", "--no-edit", "b", check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn(PY, self.unmerged(self.repo))
        self.assertTrue("<<<<<<< HEAD" in (self.repo / PY).read_text(), "no conflict markers")

    def test_install_is_idempotent_and_check_says_so(self) -> None:
        def check() -> int:
            return run(self.repo, sys.executable, "-I", DRIVER, "--check", check=False).returncode

        self.assertEqual(check(), 1)
        self.install()
        self.assertEqual(check(), 0)
        before = (self.repo / ".git" / "config").read_text()
        self.install()
        self.assertEqual((self.repo / ".git" / "config").read_text(), before)

    def test_the_gitattributes_name_both_clients(self) -> None:
        for p in (PY, TS):
            r = self.git("check-attr", "merge", "--", p)
            self.assertTrue(r.stdout.strip().endswith(": salsa-sdk"), r.stdout)


if __name__ == "__main__":
    unittest.main()
