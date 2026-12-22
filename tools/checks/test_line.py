"""tools/checks/line, in a repository of its own: the real gate-line.sh, gatelib.sh and vm-pauses,
a stub of discover.py, a gate whose lines say which version of their script ran, and stand-ins
for the release binaries with cargo's dep-info beside them.

    python3 -I tools/checks/test_line.py [--jobs N] [NAME…]    (line.unit: --jobs 4)
    python3 -m unittest discover -s tools/checks -p test_line.py    (one at a time)

The tests do little but wait for the processes they start, and each has a repository, a scratch
and processes of its own, so they run side by side on threads of one process (`--jobs`): line.unit
took 7.6 s one at a time on a machine at a load of 7, and 14 to 22 s at a busier one's.
"""

from __future__ import annotations

import os
import re
import shutil
import signal
import subprocess
import tempfile
import sys
import threading
import time
import traceback
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
GATE = "checks/demo/gate.sh"
ZERO = "checks/00-skeleton/gate.sh"
OTHER = "checks/other/gate.sh"
# What a stub of `just gate --plan` prints: setup steps, a line of each kind, and one with no
# pass recorded yet. (The format is tools/checks/run's `describe`.)
PLAN = """Changed paths: 2 · areas: demo, other
Checks to run: 8 (+1 setup)
  00.build.release  79 s  [setup]
  demo.text  0 s
  demo.fails  1 s
  demo.fast  2 s
  demo.reads  0 s
  other.text  ?
  other.long  45 s
  e2e  300 s  [serial]
  map.lint  0 s
"""


def line_run(gate: str, name: str) -> str:
    return f"bash tools/checks/gate-line.sh {gate} {name}"


CHECKS = [
    {"name": "00.build.release", "run": line_run(ZERO, "build.release"), "setup": True, "timeout": 60},
    {"name": "demo.text", "run": line_run(GATE, "text"), "timeout": 60},
    {"name": "other.text", "run": line_run(OTHER, "text"), "timeout": 60},
    {"name": "other.long", "run": line_run(OTHER, "long"), "timeout": 60},
    {"name": "other.scratch", "run": line_run(OTHER, "scratch"), "timeout": 60},
    {"name": "demo.fast", "run": line_run(GATE, "fast"), "needs": ["00.build.release"], "timeout": 60},
    {"name": "demo.fails", "run": line_run(GATE, "fails"), "timeout": 60},
    {"name": "demo.waits", "run": line_run(GATE, "waits"), "timeout": 60},
    {"name": "demo.slow", "run": line_run(GATE, "slow"), "timeout": 60},
    {"name": "demo.reads", "run": line_run(GATE, "reads"), "needs": ["00.tests.list"], "timeout": 60},
    {"name": "demo.copy", "run": line_run(GATE, "copy"), "timeout": 60},
    {"name": "demo.m", "run": line_run(GATE, "m"), "timeout": 60},
    {"name": "demo.none", "run": line_run(GATE, "none"), "timeout": 60},
    {"name": "demo.alone", "run": line_run(GATE, "text"), "alone": True, "serial": True, "timeout": 60},
    {"name": "demo.npm", "run": line_run(GATE, "npm"), "needs": ["00.web.install"], "timeout": 60},
    {"name": "demo.codecs", "run": line_run(GATE, "codecs"), "needs": ["00.web.build"], "timeout": 60},
    {"name": "00.web.typecheck", "run": line_run(ZERO, "web.typecheck"), "needs": ["00.web.build"], "timeout": 60},
    {"name": "e2e", "run": "bash tools/checks/e2e.sh", "needs": ["00.build.release"], "timeout": 60},
    {"name": "map.lint", "run": "bash -c 'echo map.lint >>\"$LINE_TEST_OUT\"'", "timeout": 60},
]


def sh(*args: str, cwd: Path) -> str:
    return subprocess.run(args, cwd=cwd, check=True, text=True, capture_output=True).stdout.strip()


class LineTest(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp(prefix="test-line-"))
        self.repo = self.dir / "repo"
        self.out = self.dir / "ran.txt"  # what each try's script wrote: its version and where it ran
        repo = self.repo
        for path in ("tools/checks/line", "tools/checks/gatelib.sh", "tools/vm-pauses", "tools/checks/gate-line.sh",
                     "web/tests/e2e/web-root.ts"):
            (repo / path).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / path, repo / path)
        self.write("tools/checks/areas.toml", '[checks]\nwrap = ["nix", "develop", "-c"]\nmerge_seconds = 10\n')
        # A stand-in for tools/checks/run, and for GATE_TURN's command: it prints the test's plan
        # for `--plan` (once the file `go` is there, when `hold` is), and records how it was called.
        self.write("tools/checks/run", f'#!/bin/sh\necho "$*" >>{self.dir / "gate-calls.txt"}\n'
                   f'[ "$1" = "--plan" ] && {{ while [ -e {self.dir / "hold"} ] && [ ! -e {self.dir / "go"} ]; do sleep 0.05; done; '
                   f'exec cat {self.dir / "plan.txt"}; }}\nexit 3\n')
        (repo / "tools/checks/run").chmod(0o755)
        self.write("tools/checks/discover.py", f"import json\nprint(json.dumps({{'checks': {CHECKS!r}, 'areas': {{}}}}))\n")
        self.write(".gitignore", "/target/\n/web/node_modules/\n/web/dist/\n/web/packages/client/src/display/codecs/\n")
        self.write("web/package-lock.json", "{}\n")
        self.write("crates/salsa-codecs/src/lib.rs", "\n")
        # As gate 00 has it: the build is an `env` with the settings of a change's build.
        self.write(ZERO, 'source "$REPO_ROOT/tools/checks/gatelib.sh"\nrelease_env=()\n'
                   'check build.release --timeout 60 -- env "${release_env[@]}" cargo build --release --locked '
                   "-p salsa -p salsa-dev\n")
        self.write(GATE, 'source "$REPO_ROOT/tools/checks/gatelib.sh"\n'
                   'check fast -- bash "$GATE_DIR/fast.sh"\n'
                   "check fails -- bash -c 'echo the line said why; exit 3'\n"
                   "check reads -- true\n"
                   "check npm -- bash -c 'echo demo.npm >>\"$LINE_TEST_OUT\"'\n"
                   "check codecs -- bash -c 'echo demo.codecs >>\"$LINE_TEST_OUT\"'\n"
                   "check text -- bash -c 'echo demo.text >>\"$LINE_TEST_OUT\"'\n"
                   "check slow -- bash -c 'echo $$ >>\"$LINE_TEST_OUT\"; sleep 60'\n"
                   # until other.scratch has made its file (a deadline, not a fixed time)
                   "check waits -- timeout 30 bash -c 'until [ -e \"$LINE_TEST_OUT.mine\" ]; do sleep 0.02; done'\n"
                   # the e2e suite's copy of web/dist (web-root.ts itself), and what the copy serves
                   'check copy -- node "$GATE_DIR/copy.mjs"\n'
                   # a measure whose value grows by one a try, and a metric past its limit
                   "measure m -- bash -c 'echo m >>\"$LINE_TEST_OUT\"; "
                   "printf \"{\\\"a\\\": {\\\"p50\\\": %s.5}, \\\"n\\\": 60}\" $(wc -l <\"$LINE_TEST_OUT\")'\n"
                   "metric m m_p50 .a.p50 le 20 ms\n"
                   "metric m m_n .n ge 100 keys\n"
                   "measure none -- true\n"
                   "metric none none_v .v le 1 ms\n")
        self.write("checks/demo/copy.mjs",
                   "import { appendFileSync, readFileSync } from 'node:fs';\n"
                   "const { copyWebBuild } = await import(`${process.env.REPO_ROOT}/web/tests/e2e/web-root.ts`);\n"
                   "const root = copyWebBuild();\n"
                   "appendFileSync(process.env.LINE_TEST_OUT, readFileSync(`${root}/app/index.html`, 'utf8'));\n")
        self.write(OTHER, 'source "$REPO_ROOT/tools/checks/gatelib.sh"\n'
                   "check text -- bash -c 'echo other.text >>\"$LINE_TEST_OUT\"'\n"
                   "check long -- bash -c 'echo other.long >>\"$LINE_TEST_OUT\"'\n"
                   # its scratch lasts until a line of another gate (demo.text) has started and ended
                   "check scratch -- timeout 30 bash -c 'touch \"$GATE_TMP/mine\" \"$LINE_TEST_OUT.mine\"; "
                   "until grep -qx demo.text \"$LINE_TEST_OUT\"; do sleep 0.02; done; test -e \"$GATE_TMP/mine\"'\n")
        self.script("one")
        self.write("crates/salsa/src/main.rs", "fn main() {}\n")
        sh("git", "init", "-q", "-b", "main", cwd=repo)
        sh("git", "add", "-A", cwd=repo)
        sh("git", "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "one", cwd=repo)
        self.script("two")
        sh("git", "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qam", "two", cwd=repo)
        self.build()

    def tearDown(self):
        shutil.rmtree(self.dir, ignore_errors=True)

    def write(self, path: str, text: str) -> None:
        (self.repo / path).parent.mkdir(parents=True, exist_ok=True)
        (self.repo / path).write_text(text)

    def script(self, version: str) -> None:
        # What ran (the version), where (git's idea of HEAD in the tree that runs), and that
        # the binaries are the checkout's.
        self.write("checks/demo/fast.sh",
                   f'echo "{version} $(git -C "$REPO_ROOT" rev-parse HEAD) $(cat "$REPO_ROOT/target/release/salsa")"'
                   f' >>"$LINE_TEST_OUT"\necho {version} ran\n')

    def build(self) -> None:
        """Stand-ins for the release binaries, built after every source, with cargo's dep-info."""
        release = self.repo / "target/release"
        release.mkdir(parents=True, exist_ok=True)
        for name in ("salsa", "salsa-dev"):
            (release / f"{name}.d").write_text(f"{release / name}: {self.repo / 'crates/salsa/src/main.rs'}\n")
            (release / name).write_text("built\n")
        later = time.time() + 5  # wall clock: a file's mtime is on it
        for name in ("salsa", "salsa-dev"):
            os.utime(release / name, (later, later))

    def line(self, *args: str, **env_: str) -> subprocess.CompletedProcess:
        env = dict(os.environ, IN_NIX_SHELL="test", GATE_TURN_HELD="test_line.py", LINE_DIR=str(self.dir / "scratch"),
                   LINE_TEST_OUT=str(self.out))
        env.update(env_)
        env.pop("GATE_KEEP_TMP", None)
        return subprocess.run(["python3", "-I", str(self.repo / "tools/checks/line"), *args], cwd=self.repo,
                              env=env, text=True, capture_output=True, timeout=120, check=False)

    def ran(self) -> list[str]:
        return self.out.read_text().splitlines() if self.out.exists() else []

    def scratch_left(self) -> list[str]:
        where = self.dir / "scratch"
        return sorted(p.name for p in where.iterdir()) if where.exists() else []

    def test_repeats_print_each_try_and_the_median(self):
        r = self.line("demo.fast", "--repeat", "3")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        tries = re.findall(r"^  demo\.fast  try (\d)  pass  ([\d.]+) s  load [\d.]+  no pause  target/release/salsa$",
                           r.stdout, re.MULTILINE)
        self.assertEqual([t for t, _ in tries], ["1", "2", "3"], r.stdout)
        times = " ".join(s for _, s in tries)
        self.assertRegex(r.stdout, rf"demo\.fast: {re.escape(times)} s; median [\d.]+ s; 3 of 3 passed; load ")
        head = sh("git", "rev-parse", "HEAD", cwd=self.repo)
        self.assertEqual(self.ran(), [f"two {head} built"] * 3)
        self.assertEqual(self.scratch_left(), [], "a run that passed leaves nothing")

    def test_at_runs_the_scripts_of_that_commit_on_the_checkouts_binaries(self):
        old = sh("git", "rev-parse", "HEAD~1", cwd=self.repo)
        r = self.line("demo.fast", "--repeat", "2", "--at", "HEAD~1")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn(f"at HEAD~1 ({old[:8]})", r.stdout)
        self.assertEqual(self.ran(), [f"one {old} built"] * 2)
        self.assertEqual(self.scratch_left(), [], "the checkout of HEAD~1 is deleted")
        self.assertEqual(sh("git", "status", "--porcelain", cwd=self.repo), "", "the checkout is untouched")

    def at_dir(self, rev: str = "HEAD", profile: str = "release") -> Path:
        """What `tools/harness/at REV --into DIR` leaves: the three binaries, then `rev`."""
        old = self.dir / "old"
        old.mkdir(exist_ok=True)
        for name in ("salsa", "salsa-dev", "salsa-client"):
            (old / name).write_text(f"old {name}\n")
        earlier = time.time() - 60  # wall clock: a file's mtime is on it
        for name in ("salsa", "salsa-dev", "salsa-client"):
            os.utime(old / name, (earlier, earlier))
        (old / "rev").write_text(f"{sh('git', 'rev-parse', rev, cwd=self.repo)} {profile}\n")
        return old

    def bin_script(self, version: str) -> None:
        # The fixture line prints which salsa it found where the gate scripts look (and what it says).
        self.write("checks/demo/fast.sh", f'echo "{version} $(readlink -f "$REPO_ROOT/target/release/salsa") '
                   f'$(cat "$REPO_ROOT/target/release/salsa-dev")" >>"$LINE_TEST_OUT"\n')

    def test_bin_runs_the_lines_on_dirs_binaries_with_the_working_trees_scripts(self):
        old = self.at_dir("HEAD~1")
        self.bin_script("edited")  # an edit not committed: --bin alone runs it, as the checkout would
        r = self.line("demo.fast", "--repeat", "2", "--bin", str(old))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(self.ran(), [f"edited {old}/salsa old salsa-dev"] * 2)
        sha = sh("git", "rev-parse", "HEAD~1", cwd=self.repo)
        self.assertRegex(r.stdout, rf"(?m)^  demo\.fast  try 1  pass  [\d.]+ s  load [\d.]+  no pause  {re.escape(str(old))}/salsa$")
        self.assertIn(f", on {old}'s binaries ({sha[:8]}, release)", r.stdout)
        self.assertEqual((self.repo / "target/release/salsa").read_text(), "built\n", "the checkout's are untouched")
        self.assertFalse((self.repo / "target/release/salsa").is_symlink())
        self.assertEqual(self.scratch_left(), [])
        # The same without --bin: the checkout's binary, under the same script.
        self.out.unlink()
        r = self.line("demo.fast", "--repeat", "2")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(self.ran(), [f"edited {self.repo}/target/release/salsa built"] * 2)

    def test_bin_carries_every_edit_from_head_staged_or_not(self):
        # A path committed, then `git rm`'d; a new helper staged and then edited again; the line's
        # script staged: the tree --bin runs is the working tree's, as the checkout's run is.
        self.write("crates/gone.txt", "here\n")
        sh("git", "add", "crates/gone.txt", cwd=self.repo)
        sh("git", "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "three", cwd=self.repo)
        sh("git", "rm", "-q", "crates/gone.txt", cwd=self.repo)
        self.write("checks/demo/helper.sh", "echo staged-helper\n")
        self.write("checks/demo/fast.sh", 'echo "staged $(bash "$REPO_ROOT/checks/demo/helper.sh") '
                   '$(test -e "$REPO_ROOT/crates/gone.txt" && echo present || echo gone) '
                   '$(readlink -f "$REPO_ROOT/target/release/salsa")" >>"$LINE_TEST_OUT"\n')
        sh("git", "add", "-A", "checks", cwd=self.repo)
        self.write("checks/demo/helper.sh", "echo edited-helper\n")  # and edited again, not staged
        old = self.at_dir("HEAD~1")
        r = self.line("demo.fast", "--bin", str(old))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("the working tree's edits copied over it", r.stdout)
        r = self.line("demo.fast")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(self.ran(), [f"staged edited-helper gone {old}/salsa",
                                      f"staged edited-helper gone {self.repo}/target/release/salsa"])

    def fingerprint(self, built: Path, profile: int) -> None:
        """cargo's record of how it built `built`/salsa: a hard link to deps/salsa-HASH, and that
        hash's fingerprint with the profile's settings."""
        stamp = f"{profile:016x}"
        (built / "deps").mkdir(parents=True, exist_ok=True)
        (built / "deps" / f"salsa-{stamp}").unlink(missing_ok=True)
        os.link(built / "salsa", built / "deps" / f"salsa-{stamp}")
        info = built / ".fingerprint" / f"salsa-{stamp}"
        info.mkdir(parents=True, exist_ok=True)
        (info / "bin-salsa.json").write_text(f'{{"rustc": 1, "profile": {profile}, "rustflags": [], "config": 2}}')

    def test_bin_says_when_dirs_binaries_are_built_otherwise_than_the_checkouts(self):
        old = self.at_dir("HEAD~1")
        built = old / "src/target/release"
        built.mkdir(parents=True)
        shutil.copy2(old / "salsa", built / "salsa")  # as `at` puts it: a copy, its mtime kept
        self.fingerprint(built, 7)
        self.fingerprint(self.repo / "target/release", 9)  # a change's build: other settings
        r = self.line("demo.fast", "--bin", str(old))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn(f"line: {old}/salsa and this checkout's target/release/salsa are built with other cargo "
                      "settings", r.stdout)
        self.assertIn("tools/harness/at HEAD --into DIR --release, and --bin DIR", r.stdout)
        self.assertRegex(r.stdout, r"demo\.fast: .*; built otherwise than target/release/salsa \(above\)$")
        # Built alike (two `at` DIRs, or a plain release build here): nothing to say.
        shutil.rmtree(self.repo / "target/release/.fingerprint")
        self.fingerprint(self.repo / "target/release", 7)
        r = self.line("demo.fast", "--bin", str(old))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertNotIn("other cargo settings", r.stdout)
        self.assertNotIn("built otherwise", r.stdout)

    def test_bin_with_at_runs_that_commits_scripts_and_binaries(self):
        old = self.at_dir("HEAD~1")
        r = self.line("demo.fast", "--at", "HEAD~1", "--bin", str(old))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        sha = sh("git", "rev-parse", "HEAD~1", cwd=self.repo)
        self.assertEqual(self.ran(), [f"one {sha} old salsa"], "HEAD~1's script, DIR's binary")
        # A script that reads the other binaries, and web/dist: a copy of DIR's, when it has a dist.
        self.write("checks/demo/fast.sh", 'echo "$(readlink -f "$REPO_ROOT/target/release/salsa-client") '
                   '$(cat "$REPO_ROOT/web/dist/mark")" >>"$LINE_TEST_OUT"\n')
        sh("git", "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qam", "three", cwd=self.repo)
        old = self.at_dir("HEAD")
        (old / "dist").mkdir()
        (old / "dist/mark").write_text("old's dist\n")
        self.out.unlink()
        r = self.line("demo.fast", "--at", "HEAD", "--bin", str(old))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(self.ran(), [f"{old}/salsa-client old's dist"])
        self.assertIn("release, and its dist)", r.stdout)
        self.assertEqual(self.scratch_left(), [])

    def test_the_e2e_suites_copy_of_web_dist_works_with_at_and_bin(self):
        # The e2e measures (25.video) copy web/dist with web-root.ts's cpSync, which copies a link
        # as the link itself and fails: each tree of line's own holds a real copy, the checkout's
        # or DIR's, which the suite's copy then serves.
        dist = self.repo / "web/dist/app"
        dist.mkdir(parents=True)
        (dist / "index.html").write_text("the checkout's page\n")
        old = self.at_dir("HEAD")
        r = self.line("demo.copy", "--bin", str(old))  # at without --web: the checkout's dist
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        (old / "dist/app").mkdir(parents=True)
        (old / "dist/app/index.html").write_text("old's page\n")
        r = self.line("demo.copy", "--bin", str(old))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        r = self.line("demo.copy", "--at", "HEAD", "--bin", str(old))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        r = self.line("demo.copy", "--at", "HEAD~1")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        r = self.line("demo.copy")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(self.ran(), ["the checkout's page", "old's page", "old's page", "the checkout's page",
                                      "the checkout's page"])
        self.assertFalse((self.repo / "web/dist").is_symlink())
        self.assertEqual((dist / "index.html").read_text(), "the checkout's page\n", "the checkout's is untouched")
        self.assertEqual((old / "dist/app/index.html").read_text(), "old's page\n", "and DIR's")
        self.assertEqual(self.scratch_left(), [])

    def test_a_measures_tries_end_with_its_metrics(self):
        old = self.at_dir("HEAD")
        r = self.line("demo.m", "demo.none", "--repeat", "3", "--bin", str(old))
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)  # m_n is past its limit
        tries = re.findall(r"(?m)^  demo\.m  try (\d)  FAIL \(exit 1\)  .*  m_p50=(\S+)  m_n=(\S+)$", r.stdout)
        self.assertEqual(tries, [("1", "1.5", "60✗"), ("2", "2.5", "60✗"), ("3", "3.5", "60✗")], r.stdout)
        self.assertRegex(r.stdout, r"(?m)^  demo\.none  try 1  FAIL \(exit 1\)  .*  none_v=\?✗$")
        self.assertIn("\n  m_p50: 1.5 2.5 3.5 ms; median 2.5\n  m_n: 60✗ 60✗ 60✗ keys; median 60\n", r.stdout)
        self.assertIn("\n  none_v: ?✗ ?✗ ?✗ ms\n", r.stdout)
        # A line that is no measure ends as it did.
        r = self.line("demo.fast")
        self.assertRegex(r.stdout, r"(?m)^  demo\.fast  try 1  pass  .*target/release/salsa$")

    def test_bin_refuses_a_dir_it_cannot_run_before_the_turn(self):
        stub = self.gate_stub(PLAN)
        old = self.at_dir("HEAD~1")
        (old / "salsa").unlink()
        r = self.line("demo.fast", "--bin", str(old), GATE_TURN_HELD="", **stub)
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn(f"--bin {old}: no {old}/salsa: it isn't what tools/harness/at", r.stdout)
        self.at_dir("HEAD~1", profile="debug")
        r = self.line("demo.fast", "--bin", str(old), GATE_TURN_HELD="", **stub)
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn("its binaries are debug ones", r.stdout)
        self.at_dir("HEAD~1")
        r = self.line("demo.fast", "--at", "HEAD", "--bin", str(old), GATE_TURN_HELD="", **stub)
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn("not --at's", r.stdout)
        later = time.time() + 60  # wall clock: a file's mtime is on it
        os.utime(old / "salsa-dev", (later, later))
        r = self.line("demo.fast", "--bin", str(old), GATE_TURN_HELD="", **stub)
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn(f"{old}/salsa-dev is newer than {old}/rev", r.stdout)
        (old / "rev").unlink()
        r = self.line("demo.fast", "--bin", str(old), GATE_TURN_HELD="", **stub)
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn(f"no {old}/rev", r.stdout)
        self.assertEqual(self.gate_calls(), [], "refused before the lock")
        self.assertEqual(self.ran(), [])
        self.assertEqual(self.scratch_left(), [])

    def test_bin_refuses_a_binary_older_than_a_source_in_dirs_checkout(self):
        old = self.at_dir("HEAD~1")
        built = old / "src/target/release"
        built.mkdir(parents=True)
        source = old / "src/main.rs"
        source.write_text("fn main() {}\n")
        (built / "salsa-dev.d").write_text(f"{built / 'salsa-dev'}: {source}\n")
        r = self.line("demo.fast", "--bin", str(old))
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn(f"{old}/salsa-dev is older than {source}", r.stdout)
        earlier = time.time() - 120  # wall clock: a file's mtime is on it
        os.utime(source, (earlier, earlier))
        r = self.line("demo.fast", "--bin", str(old))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_tries_of_several_lines_take_turns(self):
        r = self.line("demo.fast", "demo.fails", "--repeat", "2", "--at", "HEAD")
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        order = re.findall(r"^  (\S+)  try (\d)", r.stdout, re.MULTILINE)
        self.assertEqual(order, [("demo.fast", "1"), ("demo.fails", "1"), ("demo.fast", "2"), ("demo.fails", "2")],
                         r.stdout)
        self.assertIn("demo.fast: ", r.stdout)
        self.assertIn("2 of 2 passed", r.stdout)

    def test_a_missing_binary_is_refused_with_what_to_build(self):
        (self.repo / "target/release/salsa-dev").unlink()
        r = self.line("demo.fast", "--repeat", "3")
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn("no target/release/salsa-dev", r.stdout)
        self.assertIn("tools/checks/line 00.build.release (cargo build --release --locked -p salsa -p salsa-dev)",
                      r.stdout)
        self.assertEqual(self.ran(), [], "nothing ran")

    def test_a_binary_older_than_its_sources_is_refused(self):
        source = self.repo / "crates/salsa/src/main.rs"
        later = time.time() + 60  # wall clock: a file's mtime is on it
        os.utime(source, (later, later))
        r = self.line("demo.fast")
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn("target/release/salsa is older than crates/salsa/src/main.rs", r.stdout)
        self.assertEqual(self.ran(), [])

    def test_a_failed_try_fails_and_keeps_its_run(self):
        r = self.line("demo.fails", "--repeat", "2")
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertRegex(r.stdout, r"demo\.fails  try 1  FAIL \(exit 1\)")
        self.assertIn("the line said why", r.stdout, "the log's end is printed")
        self.assertIn("0 of 2 passed", r.stdout)
        kept = re.search(r"^line: kept (\S+) ", r.stdout, re.MULTILINE)
        self.assertTrue(kept, r.stdout)
        self.assertTrue((Path(kept.group(1)) / "runs/demo.fails.1/gate-results/demo.fails.jsonl").exists())
        self.assertTrue((Path(kept.group(1)) / "logs/demo.fails.2.log").exists())

    def test_what_it_cannot_run_is_refused(self):
        r = self.line("demo.reads", "demo.nope", "e2e", "demo.fast", "--at", "no-such-rev")
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn("--at no-such-rev: no such commit", r.stdout)
        r = self.line("demo.reads", "demo.fas", "e2e")
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn("demo.reads: it reads what the step 00.tests.list leaves in a check run", r.stdout)
        self.assertIn("`just gate --only demo.reads`", r.stdout)
        self.assertIn("demo.fas: no such check (did you mean demo.fast?)", r.stdout)
        self.assertIn("e2e: not a gate's line", r.stdout)
        self.assertEqual(self.ran(), [])
        self.assertEqual(self.scratch_left(), [])

    def test_an_interrupt_stops_the_try_and_leaves_nothing(self):
        env = dict(os.environ, IN_NIX_SHELL="test", GATE_TURN_HELD="test_line.py", LINE_DIR=str(self.dir / "scratch"),
                   LINE_TEST_OUT=str(self.out))
        proc = subprocess.Popen(["python3", "-I", str(self.repo / "tools/checks/line"), "demo.slow"], cwd=self.repo,
                                env=env, text=True, stdout=subprocess.PIPE)
        deadline = time.monotonic() + 30
        while not self.ran() and time.monotonic() < deadline:
            time.sleep(0.05)
        self.assertTrue(self.ran(), "the line started")
        proc.send_signal(signal.SIGINT)
        out, _ = proc.communicate(timeout=30)
        self.assertEqual(proc.returncode, 130, out)
        self.assertIn("line: interrupted", out)
        pid = int(self.ran()[0])
        with self.assertRaises(ProcessLookupError, msg="the line's command is stopped"):
            os.kill(pid, 0)
        self.assertEqual(self.scratch_left(), [])

    def test_trace_shows_the_lines_script_traced(self):
        r = self.line("-x", "demo.fast")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("+ fast.sh:2: echo two ran", r.stdout)

    def test_the_environment_is_a_gate_runs(self):
        self.write("checks/demo/fast.sh", "env | grep -E '^(GATE_|TMPDIR=)' | sort >>\"$LINE_TEST_OUT\"\n")
        r = self.line("demo.fast", "--keep")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        env = dict(v.split("=", 1) for v in self.ran())
        self.assertEqual(env["GATE_ROOT"], str(self.repo))
        self.assertEqual(env["GATE_SCOPE"], "only")
        self.assertEqual(env["GATE_CHECK"], "demo.fast")
        self.assertEqual(env["GATE_TMP"], env["TMPDIR"] + "/gate-tmp/demo", "the scratch is in the try's TMPDIR")
        self.assertFalse(Path(env["TMPDIR"]).exists(), "the try's TMPDIR is deleted")
        kept = Path(re.search(r"^line: kept (\S+) ", r.stdout, re.MULTILINE).group(1))
        self.assertEqual(env["GATE_RUN_DIR"], str(kept / "runs/demo.fast.1"))
        self.assertTrue((kept / "runs/demo.fast.1/tmp/demo").is_dir(), "--keep keeps the scratch (GATE_KEEP_TMP)")
        self.assertTrue((kept / "logs/vm-pauses.log").exists())

    def gate_stub(self, plan: str, hold: bool = False) -> dict[str, str]:
        """The checkout's stand-in for tools/checks/run prints `plan` for `--plan`, and is
        GATE_TURN's command too: it records how it was called.
        `hold`: it prints the plan only once the file `go` is in the test's directory."""
        (self.dir / "plan.txt").write_text(plan)
        if hold:
            (self.dir / "hold").touch()
        return {"GATE_TURN": str(self.repo / "tools/checks/run")}

    def gate_calls(self) -> list[str]:
        calls = self.dir / "gate-calls.txt"
        return calls.read_text().splitlines() if calls.exists() else []

    def test_plan_runs_the_lines_that_need_no_step_and_names_the_rest(self):
        r = self.line("--plan", "--base", "main", **self.gate_stub(PLAN), GATE_TURN_HELD="")
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertEqual(sorted(self.ran()), ["demo.text", "map.lint", "other.text"],
                         "only the checks that need no step ran, a gate's line or not")
        self.assertRegex(r.stdout, r"(?m)^  demo\.fails  FAIL \(exit 1\)  [\d.]+ s$")
        self.assertRegex(r.stdout, r"line: demo\.fails FAILED \(exit 1\): \S+/logs/demo\.fails\.1\.log:\n(.*\n)*"
                         r".*the line said why\n(.*\n)*line: left to", "a failure's log's end is printed last")
        self.assertRegex(r.stdout, r"(?m)^  other\.text  pass  [\d.]+ s$")
        self.assertIn("  needs 00.tests.list: demo.reads\n", r.stdout)
        self.assertIn("  needs 00.build.release: demo.fast e2e\n", r.stdout)
        self.assertIn("  slow (45 s typical): other.long\n", r.stdout)
        self.assertRegex(r.stdout, r"line: --plan: 3 of 4 passed in [\d.]+ s; FAILED: demo\.fails; 4 left to `just gate`")
        self.assertEqual(self.gate_calls(), ["--plan --base main"], "no turn taken, nothing but the plan read")
        self.assertTrue(re.search(r"^line: kept (\S+) ", r.stdout, re.MULTILINE), "a failure's run is kept")

    def test_plan_leaves_a_measure_to_just_gate(self):
        # A measure is the check of the change that adds it (discover.py: its first run),
        # and wants the machine to itself: --plan, which takes no turn, doesn't run it.
        plan = ("Changed paths: 1 · areas: demo\nChecks affected: 2 · passes that stand: 0 · to run: 2 (+0 setup)\n"
                "  demo.text  0 s\n  demo.alone  ?  [serial]\n")
        r = self.line("--plan", **self.gate_stub(plan))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(self.ran(), ["demo.text"])
        self.assertIn("  it runs with the machine to itself (a measure): demo.alone\n", r.stdout)
        self.assertRegex(r.stdout, r"line: --plan: 1 of 1 passed in [\d.]+ s; 1 left to `just gate`")

    def test_plan_passes_on_the_working_tree_and_leaves_nothing(self):
        self.write("checks/demo/new.txt", "an untracked file the lines may read\n")
        plan = PLAN.replace("  demo.fails  1 s\n", "").replace("to run: 8", "to run: 7")
        r = self.line("--plan", **self.gate_stub(plan))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn(", changed), no build, no turn", r.stdout)
        self.assertRegex(r.stdout, r"line: --plan: 3 of 3 passed in [\d.]+ s; 4 left")
        self.assertEqual(self.scratch_left(), [])

    def test_plan_lines_side_by_side_keep_their_scratch(self):
        # The first line of a run deletes the scratch the run directories beside its own left
        # (gate-line.sh): with every line's run directory side by side, a line starting in one gate
        # deleted the scratch of a line still running in another. demo.text starts once
        # other.scratch has made its file (demo.waits), and other.scratch ends once demo.text has run.
        plan = PLAN.replace("  other.long  45 s\n", "  other.scratch  2 s\n  demo.waits  0 s\n  demo.text  0 s\n")
        plan = plan.replace("  demo.text  0 s\n  demo.fails  1 s\n", "  demo.fails  1 s\n").replace("to run: 8", "to run: 9")
        r = self.line("--plan", **self.gate_stub(plan))
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertRegex(r.stdout, r"(?m)^  other\.scratch  pass  [\d.]+ s$")
        self.assertRegex(r.stdout, r"line: --plan: 5 of 6 passed in [\d.]+ s; FAILED: demo\.fails; 3 left")

    def test_plan_lines_share_one_e2e_list(self):
        # Each line has a run directory of its own here: the e2e.required lines (gate 00's
        # e2e-list.sh) find the one list they share in GATE_E2E_LIST, as a check run's lines do in it.
        for path, gate in ((GATE, "demo"), (OTHER, "other")):
            self.write(path, 'source "$REPO_ROOT/tools/checks/gatelib.sh"\n'
                       f"check text -- bash -c 'echo {gate} \"$GATE_E2E_LIST\" >>\"$LINE_TEST_OUT\"'\n")
        plan = "Changed paths: 1 · areas: demo, other\nChecks affected: 2 · passes that stand: 0 · to run: 2 (+0 setup)\n" \
               "  demo.text  0 s\n  other.text  0 s\n"
        r = self.line("--plan", "--keep", **self.gate_stub(plan))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        kept = re.search(r"^line: kept (\S+) ", r.stdout, re.MULTILINE).group(1)
        self.assertEqual(sorted(self.ran()), [f"demo {kept}/e2e-list.txt", f"other {kept}/e2e-list.txt"])

    def test_plan_with_nothing_to_run_passes(self):
        plan = "Changed paths: 0 · areas: none\nChecks affected: 0 · passes that stand: 0 · to run: 0 (+0 setup)\n"
        r = self.line("--plan", **self.gate_stub(plan))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("line: --plan: 0 of 0 passed", r.stdout)
        self.assertEqual(self.ran(), [])

    def test_an_interrupt_stops_the_plans_lines_and_leaves_nothing(self):
        plan = PLAN.replace("  demo.fails  1 s\n", "  demo.slow  1 s\n")
        env = dict(os.environ, IN_NIX_SHELL="test", LINE_DIR=str(self.dir / "scratch"), LINE_TEST_OUT=str(self.out),
                   **self.gate_stub(plan))
        proc = subprocess.Popen(["python3", "-I", str(self.repo / "tools/checks/line"), "--plan"], cwd=self.repo,
                                env=env, text=True, stdout=subprocess.PIPE)
        deadline = time.monotonic() + 30
        while not any(r.isdigit() for r in self.ran()) and time.monotonic() < deadline:
            time.sleep(0.05)
        proc.send_signal(signal.SIGINT)
        out, _ = proc.communicate(timeout=30)
        self.assertEqual(proc.returncode, 130, out)
        pid = int(next(r for r in self.ran() if r.isdigit()))
        with self.assertRaises(ProcessLookupError, msg="the line's command is stopped"):
            os.kill(pid, 0)
        self.assertEqual(self.scratch_left(), [])

    def test_plan_says_it_reads_the_plan_before_it_waits_for_it(self):
        # The plan takes a while: the first line comes before it, and then how long it took.
        env = dict(os.environ, IN_NIX_SHELL="test", LINE_DIR=str(self.dir / "scratch"), LINE_TEST_OUT=str(self.out),
                   **self.gate_stub(PLAN, hold=True))
        env.pop("LINE_PLAN_SAID", None)
        proc = subprocess.Popen(["python3", "-I", str(self.repo / "tools/checks/line"), "--plan"], cwd=self.repo,
                                env=env, text=True, stdout=subprocess.PIPE)
        try:
            first = proc.stdout.readline()
            self.assertTrue(first.startswith("line: reading the plan (just gate --plan)…"), first)
            self.assertEqual(self.ran(), [], "nothing ran before the plan was read")
        finally:
            (self.dir / "go").touch()
            rest, _ = proc.communicate(timeout=60)
        self.assertRegex(rest, r"^line: read the plan in \d+ s: 8 checks to run\n")
        self.assertNotIn("reading the plan", rest, "said once")

    def test_plan_runs_a_line_that_needs_node_modules_when_they_are_current(self):
        plan = PLAN.replace("to run: 8", "to run: 9").replace("  map.lint  0 s\n", "  map.lint  0 s\n  demo.npm  1 s\n")
        installed = self.repo / "web/node_modules/.package-lock.json"
        r = self.line("--plan", **self.gate_stub(plan))
        self.assertNotIn("demo.npm", self.ran())
        self.assertIn("  needs 00.web.install (and no web/node_modules/.package-lock.json: tools/checks/line "
                      "00.web.install): demo.npm\n", r.stdout)
        installed.parent.mkdir(parents=True)
        installed.write_text("{}\n")
        later = time.time() + 5  # wall clock: a file's mtime is on it
        os.utime(installed, (later, later))
        r = self.line("--plan", **self.gate_stub(plan))
        self.assertIn("demo.npm", self.ran())
        self.assertRegex(r.stdout, r"(?m)^  demo\.npm  pass  [\d.]+ s$")
        self.assertIn("need no step but 00.web.install, whose output here is current", r.stdout)
        self.assertRegex(r.stdout, r"line: --plan: 4 of 5 passed in [\d.]+ s; FAILED: demo\.fails; 4 left")
        # A lock newer than what was installed (a merge brought a package): left again, saying why.
        self.out.unlink()
        os.utime(self.repo / "web/package-lock.json", (later + 5, later + 5))
        r = self.line("--plan", **self.gate_stub(plan))
        self.assertNotIn("demo.npm", self.ran())
        self.assertIn("  needs 00.web.install (and web/node_modules/.package-lock.json is older than "
                      "web/package-lock.json: tools/checks/line 00.web.install): demo.npm\n", r.stdout)
        # A line of it alone is refused for the same reason.
        r = self.line("demo.npm")
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn("demo.npm: web/node_modules/.package-lock.json is older than web/package-lock.json: "
                      "tools/checks/line 00.web.install", r.stdout)

    def test_plan_runs_a_gate_line_that_needs_the_codecs_when_they_are_current(self):
        # A gate's line names web.build in gates.toml only when the codecs are all it reads of it;
        # gate 00's own lines that need web.build read web/dist or the packages' dist: left.
        plan = PLAN.replace("to run: 8", "to run: 10").replace(
            "  map.lint  0 s\n", "  map.lint  0 s\n  demo.codecs  1 s\n  00.web.typecheck  1 s\n")
        r = self.line("--plan", **self.gate_stub(plan))
        self.assertNotIn("demo.codecs", self.ran())
        self.assertIn("  needs 00.web.build (and no web/packages/client/src/display/codecs/salsa_codecs.js: "
                      "tools/checks/line 00.web.build): demo.codecs\n", r.stdout)
        codecs = self.repo / "web/packages/client/src/display/codecs/salsa_codecs.js"
        codecs.parent.mkdir(parents=True)
        codecs.write_text("\n")
        later = time.time() + 5  # wall clock: a file's mtime is on it
        os.utime(codecs, (later, later))
        r = self.line("--plan", **self.gate_stub(plan))
        self.assertIn("demo.codecs", self.ran())
        self.assertIn("  needs 00.web.build: 00.web.typecheck\n", r.stdout)
        # An edit of the codecs' crate since they were built: left again.
        self.out.unlink()
        os.utime(self.repo / "crates/salsa-codecs/src/lib.rs", (later + 5, later + 5))
        r = self.line("--plan", **self.gate_stub(plan))
        self.assertNotIn("demo.codecs", self.ran())
        self.assertIn("salsa_codecs.js is older than crates/salsa-codecs/src/lib.rs", r.stdout)

    def test_plan_refuses_a_plan_it_cannot_read(self):
        r = self.line("--plan", **self.gate_stub(PLAN.replace("to run: 8", "to run: 9")))
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn("printed what this can't read", r.stdout)
        r = self.line("--plan", **self.gate_stub("no such project\n"))
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertEqual(self.ran(), [])
        self.assertEqual(self.scratch_left(), [])
        r = self.line("--plan", "demo.text")
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn("--plan takes only --base and --keep", r.stderr)


def run_side_by_side(jobs: int, names: list[str]) -> int:
    """Every test (or those NAMEd), `jobs` at a time, each with a result of its own (a TestResult
    isn't shared between threads); the failures printed in full at the end, as unittest does."""
    loader = unittest.defaultTestLoader
    tests = [loader.loadTestsFromName(n, sys.modules[__name__]) for n in names] if names \
        else [loader.loadTestsFromTestCase(LineTest)]
    queue = [t for suite in tests for t in suite]
    lock = threading.Lock()
    done: list[tuple[unittest.TestCase, unittest.TestResult, float]] = []

    def work() -> None:
        while True:
            with lock:
                if not queue:
                    return
                test = queue.pop(0)
            result, started = unittest.TestResult(), time.monotonic()
            try:
                test(result)
            except BaseException:  # noqa: BLE001  what unittest's own machinery let through
                result.errors.append((test, traceback.format_exc()))
            with lock:
                done.append((test, result, time.monotonic() - started))
                ok = result.wasSuccessful()
                print(f"{'ok  ' if ok else 'FAIL'}  {time.monotonic() - started:5.2f} s  {test.id()}", flush=True)

    started = time.monotonic()
    threads = [threading.Thread(target=work, daemon=True) for _ in range(max(1, jobs))]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    bad = [(test, kind, text) for test, result, _ in done
           for kind, rows in (("ERROR", result.errors), ("FAIL", result.failures))
           for t, text in rows]
    skipped = sum(len(r.skipped) for _, r, _ in done)
    for test, kind, text in bad:
        print(f"\n{'=' * 70}\n{kind}: {test.id()}\n{'-' * 70}\n{text}", end="")
    print(f"\n{'-' * 70}\nRan {len(done)} tests in {time.monotonic() - started:.3f}s, {jobs} at a time\n")
    if bad:
        print(f"FAILED (failures and errors={len(bad)})")
        return 1
    print("OK" + (f" (skipped={skipped})" if skipped else ""))
    return 0 if done else 1


if __name__ == "__main__":
    import argparse

    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--jobs", type=int, default=1, help="tests at a time (default 1)")
    p.add_argument("names", nargs="*", help="LineTest.test_… (default: every test)")
    a = p.parse_args()
    sys.exit(run_side_by_side(a.jobs, a.names))
