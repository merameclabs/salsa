"""tools/checks/advisories, on stand-ins for deny.sh that print what cargo deny printed.

    python3 -I -m unittest discover -s tools/checks -p test_advisories.py    (line.advisories)
"""

from __future__ import annotations

import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

TOOL = Path(__file__).resolve().parent / "advisories"

# What cargo deny printed at b5ca2e5a (2026-12-10), cut short.
RED = """\
warning[duplicate]: found 2 duplicate entries for crate 'argon2'
   ┌─ /x/Cargo.lock:14:1
14 │ ╭ argon2 0.5.3 registry+https://github.com/rust-lang/crates.io-index
error[vulnerability]: `p521` can potentially leak private keys used with digest/prehash signing APIs
    ┌─ /x/Cargo.lock:277:1
    │
277 │ p521 0.14.0 registry+https://github.com/rust-lang/crates.io-index
    │ ━━━━━━━━━━━━ security vulnerability detected
    │
    ├ ID: RUSTSEC-2026-0662
    ├ Advisory: https://rustsec.org/advisories/RUSTSEC-2026-0662
error[yanked]: detected yanked crate (try `cargo update -p serde`)
    ┌─ /x/Cargo.lock:391:1
    │
391 │ serde 1.0.229 registry+https://github.com/rust-lang/crates.io-index
    │ ━━━━━━━━━━━━ yanked version
    │
    ├ serde v1.0.229
advisories FAILED, bans ok, licenses ok, sources ok
"""


class Advisories(unittest.TestCase):
    def setUp(self) -> None:
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)

    def run_tool(self, body: str, sha: str = "b5ca2e5a0123456789") -> subprocess.CompletedProcess:
        deny = Path(self.dir.name) / "deny.sh"
        deny.write_text(body)
        env = dict(os.environ, GATE_SHA=sha)
        return subprocess.run([sys.executable, "-I", str(TOOL), "--deny", str(deny)], env=env,
                              capture_output=True, text=True, timeout=30)

    def last(self, r: subprocess.CompletedProcess) -> str:
        return r.stdout.strip().splitlines()[-1]

    def test_clean(self) -> None:
        r = self.run_tool("echo 'advisories ok, bans ok, licenses ok, sources ok'\n")
        self.assertEqual(r.returncode, 0, r.stdout)
        self.assertEqual(self.last(r), "advisories: clean at b5ca2e5a")
        self.assertIn("advisories ok, bans ok", r.stdout)  # cargo deny's own output is kept

    def test_advisory_and_yanked(self) -> None:
        r = self.run_tool(f"cat <<'EOF'\n{RED}EOF\nexit 1\n")
        self.assertEqual(r.returncode, 1)
        out = r.stdout.strip().splitlines()
        self.assertIn("advisories: RUSTSEC-2026-0662 (vulnerability: p521 0.14.0)", out)
        self.assertIn("advisories: yanked serde 1.0.229", out)
        self.assertNotIn("argon2", out[-1])  # a warning is no finding
        self.assertEqual(out[-1], "advisories: 2 found at b5ca2e5a: "
                                  "RUSTSEC-2026-0662 (vulnerability: p521 0.14.0), yanked serde 1.0.229")

    def test_failure_with_no_finding_names_the_last_line(self) -> None:
        r = self.run_tool("echo 'FAIL: the advisory database could not be fetched' >&2\nexit 1\n")
        self.assertEqual(r.returncode, 1)
        self.assertEqual(self.last(r), "advisories: cargo deny failed at b5ca2e5a (exit 1): "
                                       "FAIL: the advisory database could not be fetched")

    def test_exit_code_is_kept(self) -> None:
        r = self.run_tool("exit 3\n")
        self.assertEqual(r.returncode, 3)
        self.assertEqual(self.last(r), "advisories: cargo deny failed at b5ca2e5a (exit 3): no output")

    def test_a_stale_copy_is_said(self) -> None:
        r = self.run_tool("echo 'rust.deny: the advisory database couldn'\\''t be fetched from U; checking "
                          "against the copy fetched 95 min ago (the limit is 24 h)' >&2\necho ok\n")
        self.assertEqual(r.returncode, 0)
        self.assertEqual(self.last(r), "advisories: clean at b5ca2e5a (against the copy of the database "
                                       "fetched 95 min ago: its fetch failed)")


if __name__ == "__main__":
    unittest.main()
