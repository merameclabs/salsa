"""Tests of tools/harness/dev-config: what `just dev-ssh`, `dev-embed` and `dev-login` take as
SALSA_DEV_SERVE_ARGS and SALSA_DEV_TOML. The merge's rules (a table both write is merged key by key,
a key both write takes the file's value, arrays of tables are added to), the TOML it writes reading
back as what was merged, and what it refuses, with the path (checks/harness/gate.sh's
`agent-run.unit` runs every test_*.py here; checks/harness/justfile_args.py runs the recipes' side)."""

import os
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path

TOOL = Path(__file__).resolve().parent / "dev-config"

# What `just dev-ssh` writes, in brief: tables, a dotted table, arrays of tables, and keys after a
# [[target]] that are that target's.
BASE = """\
[recording]
mode = "all"

[[witness]]
name = "local-file"
kind = "file"
path = "/tmp/w/anchors.jsonl"

[client]
downloads = "/tmp/d"

[cgroups.terminal]
memory_max = 100

[[target]]
name = "dev-ssh"
kind = "ssh"
port = 2222
tags = ["a", "b"]

[[target]]
name = "prod-ssh"
kind = "ssh"
port = 2222
tags = ["prod"]

[sandboxes]
domains = ["localhost"]
cidrs = ["127.0.0.1/32", "::1/128"]
"""


class DevConfig(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(dir=os.environ.get("GATE_TMP")))
        self.base = self.tmp / "salsa.toml"
        self.base.write_text(BASE)

    def tearDown(self):
        for p in self.tmp.iterdir():
            p.unlink()
        self.tmp.rmdir()

    def run_tool(self, *args, env=None):
        return subprocess.run([sys.executable, "-I", str(TOOL), *args], capture_output=True, text=True,
                              env={**os.environ, "SALSA_DEV_SERVE_ARGS": "", "SALSA_DEV_TOML": "", **(env or {})})

    def merge(self, text: str) -> dict:
        file = self.tmp / "mine.toml"
        file.write_text(text)
        p = self.run_tool("merge", str(self.base), str(file))
        self.assertEqual(p.returncode, 0, p.stderr)
        return tomllib.loads(p.stdout)

    def test_a_table_both_write_is_merged_and_the_files_key_wins(self):
        got = self.merge('[recording]\nmode = "off"\nfreeze_after_s = 30\n\n[policy]\nconfirm_ttl_s = 10\n')
        self.assertEqual(got["recording"], {"mode": "off", "freeze_after_s": 30})
        self.assertEqual(got["policy"], {"confirm_ttl_s": 10})
        self.assertEqual(got["client"], {"downloads": "/tmp/d"})

    def test_a_dotted_table_merges_too(self):
        got = self.merge("[cgroups.terminal]\npids_max = 64\n\n[cgroups.agent]\nmemory_max = 7\n")
        self.assertEqual(got["cgroups"], {"terminal": {"memory_max": 100, "pids_max": 64}, "agent": {"memory_max": 7}})

    def test_arrays_of_tables_get_the_files_after_the_recipes(self):
        got = self.merge('[[target]]\nname = "mine"\nkind = "ssh"\nport = 22\n[target.extra]\nx = 1\n')
        self.assertEqual([t["name"] for t in got["target"]], ["dev-ssh", "prod-ssh", "mine"])
        self.assertEqual(got["target"][0]["tags"], ["a", "b"])
        self.assertEqual(got["target"][2]["extra"], {"x": 1})
        self.assertEqual(len(got["witness"]), 1)

    def test_a_plain_array_or_a_scalar_is_replaced(self):
        got = self.merge('[sandboxes]\ndomains = ["example.test"]\n')
        self.assertEqual(got["sandboxes"], {"domains": ["example.test"], "cidrs": ["127.0.0.1/32", "::1/128"]})

    def test_every_kind_of_value_reads_back_as_it_was(self):
        text = ('[odd]\n"a key with spaces" = "quote \\" backslash \\\\ tab \\t del \\u007f é"\n'
                "f = 1.5\ninf = -inf\nt = true\nd = 1979-05-27\ndt = 1979-05-27T07:32:00Z\nlt = 07:32:00\n"
                'mixed = [1, "two", {three = 3}]\ninline = {a = {b = []}}\n')
        got = self.merge(text)
        self.assertEqual(got["odd"], tomllib.loads(text)["odd"])

    def test_a_file_that_isnt_toml_is_refused_with_its_path(self):
        file = self.tmp / "broken.toml"
        file.write_text("[policy\nconfirm_ttl_s = 10\n")
        p = self.run_tool("merge", str(self.base), str(file))
        self.assertEqual(p.returncode, 1)
        self.assertEqual(p.stdout, "")
        self.assertIn(f"{file} isn't TOML", p.stderr)
        for recipe in ("dev-ssh", "dev-embed", "dev-login"):
            p = self.run_tool("check", recipe, env={"SALSA_DEV_TOML": str(file)})
            self.assertEqual(p.returncode, 1, recipe)
            self.assertIn(f"{file} isn't TOML", p.stderr)

    def test_a_missing_file_is_refused_with_its_path(self):
        p = self.run_tool("check", "dev-ssh", env={"SALSA_DEV_TOML": str(self.tmp / "nope.toml")})
        self.assertEqual(p.returncode, 1)
        self.assertIn(f"{self.tmp / 'nope.toml'}: No such file", p.stderr)

    def test_serve_args_are_split_as_a_shell_splits_them(self):
        p = self.run_tool("args", "dev-login", env={"SALSA_DEV_SERVE_ARGS": "--lease-idle 30000  --x 'a b'"})
        self.assertEqual(p.returncode, 0, p.stderr)
        self.assertEqual(p.stdout.split("\0"), ["--lease-idle", "30000", "--x", "a b", ""])
        self.assertEqual(self.run_tool("args", "dev-ssh").stdout, "")
        self.assertEqual(self.run_tool("check", "dev-ssh").returncode, 0)

    def test_a_flag_the_recipe_writes_is_refused(self):
        for recipe, args, says in [
            ("dev-ssh", "--webtransport off", "SALSA_DEV_WEBTRANSPORT"),
            ("dev-embed", "--config=/x", "--config"),
            ("dev-login", "--lease-idle 1 --public-url https://x", "--public-url"),
        ]:
            p = self.run_tool("check", recipe, env={"SALSA_DEV_SERVE_ARGS": args})
            self.assertEqual(p.returncode, 1, recipe)
            self.assertIn(says, p.stderr)
        p = self.run_tool("check", "dev-ssh", env={"SALSA_DEV_SERVE_ARGS": "--x 'unclosed"})
        self.assertEqual(p.returncode, 1)
        self.assertIn("SALSA_DEV_SERVE_ARGS", p.stderr)


if __name__ == "__main__":
    unittest.main()
