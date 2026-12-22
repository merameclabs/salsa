"""Tests of tools/harness/at: a revision's binaries built beside the checkout, for a before/after
measure. A fixture repository stands in for Salsa's: a cargo workspace of three tiny packages
named as Salsa's binaries are, each printing the version its commit holds, so a build takes a
second (checks/harness/gate.sh's `agent-run.unit` runs every test_*.py here)."""

import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
TOOL = HERE / "at"
BINS = ("salsa", "salsa-dev", "salsa-client")

MAIN = """use std::io::Read;
fn main() {{
    println!("{name} {version}");
    if std::env::args().nth(1).as_deref() == Some("wait") {{
        let _ = std::io::stdin().read_to_end(&mut Vec::new());
    }}
}}
"""


def git(repo: Path, *args: str) -> str:
    return subprocess.run(
        ["git", "-c", "user.name=t", "-c", "user.email=t@t", *args],
        cwd=repo, check=True, capture_output=True, text=True,
    ).stdout


def write_version(repo: Path, version: str) -> None:
    for name in BINS:
        (repo / "crates" / name / "src" / "main.rs").write_text(MAIN.format(name=name, version=version))


class At(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="test-at-"))
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)
        repo = self.repo = self.tmp / "checkout"
        for name in BINS:
            (repo / "crates" / name / "src").mkdir(parents=True)
            (repo / "crates" / name / "Cargo.toml").write_text(
                f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2021"\n'
            )
        (repo / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/*"]\nresolver = "2"\n')
        (repo / ".gitignore").write_text("/target/\n")
        write_version(repo, "v1")
        subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=repo, check=True, capture_output=True)
        git(repo, "init", "-q", "-b", "main")
        git(repo, "add", "-A")
        git(repo, "commit", "-qm", "v1")
        write_version(repo, "v2")
        git(repo, "commit", "-qam", "v2")
        self.v1 = git(repo, "rev-parse", "HEAD~1").strip()
        self.v2 = git(repo, "rev-parse", "HEAD").strip()
        # The checkout in the middle of a change: an edit not committed, a file not added.
        write_version(repo, "v3-dirty")
        (repo / "notes.txt").write_text("mine\n")

    def at(self, *args: str) -> subprocess.CompletedProcess:
        return subprocess.run([str(TOOL), *args], cwd=self.repo, capture_output=True, text=True, timeout=300)

    def checkout_state(self):
        files = {
            str(p.relative_to(self.repo)): p.read_bytes()
            for p in sorted(self.repo.rglob("*"))
            if p.is_file() and ".git" not in p.relative_to(self.repo).parts
        }
        return files, git(self.repo, "status", "--porcelain"), git(self.repo, "rev-parse", "HEAD", "--abbrev-ref", "HEAD")

    def run_bin(self, path: Path) -> str:
        return subprocess.run([str(path)], check=True, capture_output=True, text=True).stdout.strip()

    def test_refuses_a_rev_that_names_no_commit(self):
        out = self.tmp / "old"
        r = self.at("no-such-branch", "--into", str(out))
        self.assertEqual(r.returncode, 2, r.stderr)
        self.assertIn("no-such-branch names no commit", r.stderr)
        self.assertFalse(out.exists())

    def test_refuses_an_into_inside_the_checkout(self):
        before = self.checkout_state()
        for into in ("old", "target/old", str(self.repo), str(self.tmp)):
            with self.subTest(into=into):
                r = self.at(self.v1, "--into", into)
                self.assertEqual(r.returncode, 2, r.stderr)
                self.assertRegex(r.stderr, "inside the checkout|holds the checkout")
        self.assertEqual(self.checkout_state(), before)
        self.assertFalse((self.repo / "old").exists())

    def test_refuses_a_src_that_is_another_repository(self):
        # DIR/src a repository of its own (a clone, with work of its own): not at's worktree, so
        # at neither checks out over it nor builds there. The fixture is a main checkout, whose
        # git dir git names relative to it (`.git`), as another repository's is.
        other = self.tmp / "other"
        other.mkdir()
        git(other, "clone", "-q", str(self.repo), "src")
        mine = other / "src" / "crates" / "salsa" / "src" / "main.rs"
        mine.write_text("// work of its own\n")
        r = self.at(self.v1, "--into", str(other))
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn("isn't a worktree", r.stderr)
        self.assertEqual(mine.read_text(), "// work of its own\n")
        self.assertFalse((other / "salsa").exists())

    def test_builds_a_rev_beside_the_checkout_and_leaves_it_untouched(self):
        before = self.checkout_state()
        out = self.tmp / "old"
        r = self.at(self.v1, "--into", str(out))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        for name in BINS:
            self.assertEqual(self.run_bin(out / name), f"{name} v1")
        self.assertEqual((out / "rev").read_text(), f"{self.v1} debug\n")
        self.assertIn(f"at: {self.v1[:12]}", r.stdout.splitlines()[-1])
        self.assertEqual(self.checkout_state(), before)
        self.assertFalse((self.repo / "target").exists())

        # A second REV into the same DIR, while the first's salsa runs: each binary goes in by a
        # rename, so the running one keeps its file and the next start takes the new one.
        running = subprocess.Popen([str(out / "salsa"), "wait"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.addCleanup(running.kill)
        assert running.stdout and running.stdin
        self.assertEqual(running.stdout.readline().strip(), "salsa v1")
        r = self.at("main", "--into", str(out))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(self.run_bin(out / "salsa"), "salsa v2")
        self.assertEqual((out / "rev").read_text(), f"{self.v2} debug\n")
        self.assertIsNone(running.poll())
        running.stdin.close()
        self.assertEqual(running.wait(timeout=10), 0)
        running.stdout.close()
        self.assertEqual(self.checkout_state(), before)
        self.assertEqual(sorted(p.name for p in out.iterdir() if p.name.startswith(".") and p.name != ".lock"), [])

    def test_says_when_rev_is_not_like_for_like_with_head(self):
        # origin/main moved on past the branch's base: REV holds a commit HEAD lacks.
        later = git(self.repo, "commit-tree", f"{self.v1}^{{tree}}", "-p", self.v1, "-m", "later").strip()
        git(self.repo, "branch", "ahead", later)
        out = self.tmp / "old"
        r = self.at("ahead", "--into", str(out))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        lines = r.stdout.splitlines()
        self.assertEqual(lines[-2], f"at: not like for like: ahead ({git(self.repo, 'rev-parse', 'ahead')[:12]}) isn't "
                         f"in HEAD's history: it has 1 commit(s) HEAD lacks (their merge-base is {self.v1[:12]}), so "
                         f"its side holds work HEAD's lacks: build at {self.v1[:12]} for the old side, or merge ahead first")
        # An ancestor of HEAD, or HEAD itself: nothing to say.
        for rev in (self.v1, "HEAD"):
            r = self.at(rev, "--into", str(out))
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
            self.assertNotIn("like for like", r.stdout + r.stderr)


if __name__ == "__main__":
    unittest.main()
