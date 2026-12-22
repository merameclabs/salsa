"""tools/checks/recorded_commit.py: a commit that a record names is an ancestor of HEAD, or one
that checks/pre-publication-commits.txt lists, to the letter; and the list itself is commits
with their records, each once."""

import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import recorded_commit  # noqa: E402

HELPER = Path(recorded_commit.__file__)
ROOT = HELPER.parents[2]
GONE = "0123456789abcdef0123456789abcdef01234567"  # a commit of no history here
SHORT = "89abcdef"  # another, as a record that shortens it writes it


def git(repo: Path, *args: str) -> str:
    return subprocess.run(["git", "-C", str(repo), "-c", "user.name=t", "-c", "user.email=t@example.com", *args],
                          check=True, capture_output=True, text=True).stdout.strip()


class RecordedCommit(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.repo = Path(tmp.name)
        git(self.repo, "init", "-q", "-b", "main")
        git(self.repo, "commit", "-q", "--allow-empty", "-m", "one")
        self.one = git(self.repo, "rev-parse", "HEAD")
        git(self.repo, "commit", "-q", "--allow-empty", "-m", "two")
        git(self.repo, "checkout", "-q", "-b", "side", self.one)
        git(self.repo, "commit", "-q", "--allow-empty", "-m", "aside")
        self.aside = git(self.repo, "rev-parse", "HEAD")
        git(self.repo, "checkout", "-q", "main")
        (self.repo / "checks").mkdir(parents=True)
        (self.repo / recorded_commit.LIST).write_text(
            f"# what the list is\n\n{GONE}  # docs/reports/a.json, measured_at\n{SHORT}  # docs/reports/b.md, Measured at\n")

    def ask(self, *args: str) -> tuple[int, str]:
        r = subprocess.run([sys.executable, "-I", str(HELPER), "--repo", str(self.repo), *args],
                           capture_output=True, text=True)
        return r.returncode, r.stdout.strip() if r.returncode == 0 else r.stderr.strip()

    def test_an_ancestor_of_head_is_in_the_history(self):
        self.assertEqual(self.ask(self.one), (0, "history"))
        self.assertEqual(self.ask(self.one[:10]), (0, "history"))
        self.assertEqual(self.ask(git(self.repo, "rev-parse", "HEAD")), (0, "history"))

    def test_a_listed_commit_is_from_before(self):
        self.assertEqual(self.ask(GONE), (0, "before"))
        self.assertEqual(self.ask(SHORT), (0, "before"))

    def test_a_listed_commit_is_matched_to_the_letter(self):
        for sha in (GONE[:12], SHORT + "0", SHORT[:7]):
            with self.subTest(sha=sha):
                code, said = self.ask(sha)
                self.assertEqual(code, 1)
                self.assertIn(f"{sha} isn't an ancestor of HEAD, and {recorded_commit.LIST} doesn't list it", said)

    def test_a_commit_that_is_neither_fails(self):
        self.assertEqual(self.ask("f" * 40)[0], 1)  # no commit at all
        self.assertEqual(self.ask(self.aside)[0], 1)  # a commit here that HEAD doesn't contain
        self.assertEqual(self.ask("--in", "side", self.aside), (0, "history"))
        self.assertEqual(self.ask("--in", self.one, git(self.repo, "rev-parse", "main"))[0], 1)  # later than REV

    def test_what_is_no_commit_id_fails(self):
        for sha in ("HEAD", "main", "abc", "G" * 40, GONE.upper(), GONE + "0", "#"):
            with self.subTest(sha=sha):
                self.assertEqual(self.ask(sha)[0], 1)

    def test_without_a_list_only_the_history_passes(self):
        (self.repo / recorded_commit.LIST).unlink()
        self.assertEqual(self.ask(self.one), (0, "history"))
        self.assertEqual(self.ask(GONE)[0], 1)


class TheList(unittest.TestCase):
    def test_each_line_is_a_commit_with_its_record_once(self):
        lines = [line for line in (ROOT / recorded_commit.LIST).read_text().splitlines()
                 if line.strip() and not line.startswith("#")]
        for line in lines:
            self.assertRegex(line, r"^[0-9a-f]{7,40}  # \S.*$")
        commits = [line.split()[0] for line in lines]
        self.assertEqual(len(commits), len(set(commits)))
        self.assertEqual(set(commits), recorded_commit.listed(ROOT))
        for line in lines:  # each record named is a file here
            for path in re.findall(r"(?:docs|testdata)/[\w./-]+\.(?:json|md)", line):
                self.assertTrue((ROOT / path).is_file(), path)


if __name__ == "__main__":
    unittest.main()
