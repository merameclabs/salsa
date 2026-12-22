"""Tests of tools/harness/dev-store, the store the dev recipes run on (SALSA_DEV_STORE), with the dev
shell's Postgres (checks/harness/gate.sh's `agent-run.unit` runs every test_*.py here)."""

import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
DEV_STORE = HERE / "dev-store"


class DevStore(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp(prefix="dev-store-", dir=os.environ.get("GATE_TMP")))
        self.state = self.dir / "state"
        self.owners: list[subprocess.Popen] = []
        self.addCleanup(self.clean)

    def clean(self):
        self.call("stop", str(self.state))
        for p in self.owners:
            p.kill()
            p.wait()
        subprocess.run([sys.executable, "-I", str(HERE.parents[1] / "tools/pg-scratch"), "stop",
                        str(self.state / "postgres"), "--rm"], capture_output=True)
        shutil.rmtree(self.dir, ignore_errors=True)

    def call(self, *args: str, store: str = "postgres") -> subprocess.CompletedProcess:
        env = dict(os.environ, SALSA_DEV_STORE=store)
        return subprocess.run([sys.executable, "-I", str(DEV_STORE), *args], capture_output=True, text=True,
                              env=env, timeout=60)

    def owner(self) -> subprocess.Popen:
        p = subprocess.Popen(["sleep", "300"])
        self.owners.append(p)
        return p

    def running(self) -> bool:
        return (self.state / "postgres/data/postmaster.pid").exists()

    def watcher(self, owner: int) -> tuple[int, str]:
        """The pid and start time of the watcher `start --owner OWNER` left for this state directory."""
        wants = ["watch", str(self.state), str(owner)]
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            for proc in Path("/proc").iterdir():
                try:
                    args = (proc / "cmdline").read_bytes().decode().rstrip("\0").split("\0")
                except (OSError, UnicodeDecodeError):
                    continue
                since = self.started_at(int(proc.name)) if proc.name.isdigit() and args[-4:-1] == wants else None
                if since is not None:
                    return int(proc.name), since
            time.sleep(0.02)  # forked, and not yet the watcher's own program
        self.fail(f"no watcher for owner {owner} of {self.state}")

    @staticmethod
    def started_at(pid: int) -> str | None:
        try:
            fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
        except OSError:
            return None
        return None if fields[0] == "Z" else fields[19]  # an ended one its parent hasn't reaped yet

    def alive(self, pid: int, since: str) -> bool:
        return self.started_at(pid) == since

    def psql(self, url: str, sql: str) -> str:
        return subprocess.run(["psql", url, "-X", "-At", "-c", sql], capture_output=True, text=True,
                              check=True).stdout.strip()

    def test_a_store_s_name_is_checked(self):
        self.assertEqual(self.call("check", store="sqlite").returncode, 0)
        self.assertEqual(self.call("check").returncode, 0)
        bad = self.call("check", store="mysql")
        self.assertEqual(bad.returncode, 1)
        self.assertIn("sqlite (the default), postgres or postgres-tls", bad.stderr)
        self.assertEqual(self.call("check", store="postgres-tls").returncode, 0)

    def test_postgres_starts_names_itself_in_the_state_directory_and_keeps_its_data(self):
        owner = self.owner()
        done = self.call("start", str(self.state), "--owner", str(owner.pid))
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertTrue(done.stdout.startswith("[store]\nurl = \"postgres://salsa@"), done.stdout)
        url = done.stdout.split('"')[1]
        self.assertEqual((self.state / "store-path").read_text(), url + "\n")
        self.assertIn("store: Postgres at", done.stderr)
        self.psql(url, "CREATE TABLE kept (x int)")
        # Stopped and started again: the same data; --fresh: none.
        self.assertEqual(self.call("stop", str(self.state)).returncode, 0)
        self.assertFalse(self.running())
        self.call("start", str(self.state), "--owner", str(owner.pid))
        self.assertEqual(self.psql(url, "SELECT count(*) FROM pg_tables WHERE tablename = 'kept'"), "1")
        # A new server: its socket's directory too, when the state directory is too deep for one.
        fresh = self.call("start", str(self.state), "--owner", str(owner.pid), "--fresh")
        url = fresh.stdout.split('"')[1]
        self.assertEqual((self.state / "store-path").read_text(), url + "\n")
        self.assertEqual(self.psql(url, "SELECT count(*) FROM pg_tables WHERE tablename = 'kept'"), "0")
        # Back on SQLite, the state directory names no other store.
        self.call("stop", str(self.state))
        sqlite = self.call("start", str(self.state), "--owner", str(owner.pid), store="sqlite")
        self.assertEqual((sqlite.returncode, sqlite.stdout), (0, ""))
        self.assertFalse((self.state / "store-path").exists())

    def test_postgres_tls_names_its_password_and_ca_and_switches_with_postgres(self):
        """store-postgres-tls: over TCP with TLS, verified; the same data as `postgres`'s."""
        owner = self.owner()
        plain = self.call("start", str(self.state), "--owner", str(owner.pid))
        self.psql(plain.stdout.split('"')[1], "CREATE TABLE kept (x int)")
        done = self.call("start", str(self.state), "--owner", str(owner.pid), store="postgres-tls")
        self.assertEqual(done.returncode, 0, done.stderr)
        data = self.state / "postgres"
        password, ca = data / "password", data / "tls/ca.pem"
        url = done.stdout.split('"')[1]
        self.assertRegex(url, r"^postgres://salsa@localhost:\d+/salsa\?sslmode=verify-full$")
        self.assertEqual(done.stdout, f'[store]\nurl = "{url}"\npassword_file = "{password}"\n'
                                      f'ca_file = "{ca}"\n\n')
        self.assertEqual((self.state / "store-path").read_text(), f"{url}\n{password}\n{ca}\n")
        answer = subprocess.run(["psql", f"{url}&sslrootcert={ca}", "-X", "-At", "-c",
                                 "SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid() UNION ALL "
                                 "SELECT count(*) > 0 FROM pg_tables WHERE tablename = 'kept'"],
                                capture_output=True, text=True, check=True,
                                env=dict(os.environ, PGPASSWORD=password.read_text().strip()))
        self.assertEqual(answer.stdout.split(), ["t", "t"])
        # And back: the Unix socket's URL, the same data.
        back = self.call("start", str(self.state), "--owner", str(owner.pid))
        self.assertEqual(back.returncode, 0, back.stderr)
        self.assertEqual(self.psql(back.stdout.split('"')[1],
                                   "SELECT count(*) FROM pg_tables WHERE tablename = 'kept'"), "1")

    def test_its_postgres_stops_when_its_owner_ends_unless_another_took_it_over(self):
        first, second = self.owner(), self.owner()
        self.call("start", str(self.state), "--owner", str(first.pid))
        self.call("start", str(self.state), "--owner", str(second.pid))
        watcher = self.watcher(first.pid)
        first.kill()
        first.wait()
        # first's watcher has seen it end and is done: it left the server running.
        deadline = time.monotonic() + 10
        while self.alive(*watcher) and time.monotonic() < deadline:
            time.sleep(0.05)
        self.assertFalse(self.alive(*watcher), "the earlier owner's watcher runs on after its owner ended")
        self.assertTrue(self.running(), "a later start's Postgres stopped when the earlier owner ended")
        second.kill()
        second.wait()
        deadline = time.monotonic() + 10
        while self.running() and time.monotonic() < deadline:
            time.sleep(0.1)
        self.assertFalse(self.running(), "its Postgres runs on after its owner was killed")

    def test_an_owner_that_is_no_process_is_refused_before_anything_starts(self):
        done = self.call("start", str(self.state), "--owner", "999999999")
        self.assertEqual(done.returncode, 1)
        self.assertIn("is no process", done.stderr)
        self.assertFalse(self.running())


class StoreFirstInTheRecipes(unittest.TestCase):
    """A recipe that starts its store does so before any `salsa` CLI reads the state directory:
    `salsa ca show` ran before it in dev-ssh and dev-login, so a state directory a run on Postgres
    had left naming its (stopped) Postgres failed every later run, on either store."""

    def test_dev_store_starts_before_the_first_salsa_cli(self):
        import re
        root = HERE.parents[1]
        recipes: dict[str, list[str]] = {}
        name = None
        for line in (root / "justfile").read_text().splitlines():
            head = re.match(r"^(@?[A-Za-z_][A-Za-z0-9_-]*)[^:=]*:(?!=)", line)
            if head:
                name = head.group(1)
                recipes[name] = []
            elif name and line.startswith("    "):
                recipes[name].append(line.strip())
            elif line and not line.startswith("#"):
                name = None
        starting = {n: body for n, body in recipes.items() if any("dev-store start" in l for l in body)}
        self.assertTrue({"_dev-ssh", "dev-login"} <= set(starting), f"the scan found {sorted(starting)}")
        for n, body in starting.items():
            first_store = next(i for i, l in enumerate(body) if "dev-store start" in l)
            for i, l in enumerate(body[:first_store]):
                if l.startswith("#"):
                    continue
                self.assertIsNone(re.search(r"target/(?:debug|release)/salsa(?: |$)", l),
                                  f"just {n}: `{l}` runs before the store starts (tools/harness/dev-store)")


class WalkInTheDocs(unittest.TestCase):
    """A `just walk` that a README or the guides write names only options the walk takes (a
    `just walk --url` that it hasn't was in the harness README's "The store on Postgres")."""

    def test_every_just_walk_written_names_options_the_walk_takes(self):
        import re
        root = HERE.parents[1]
        local = root / "tools/walk/local"
        usage = subprocess.run([sys.executable, "-I", str(local), "--help"], capture_output=True, text=True,
                               timeout=30, check=True).stdout
        taken = set(re.findall(r"(--[a-z][a-z-]*)", usage))
        seen = 0
        for doc in [root / "tools/harness/README.md", root / "tools/walk/README.md",
                    *sorted((root / "docs/guides").glob("*.md"))]:
            for n, line in enumerate(doc.read_text().splitlines(), 1):
                for call in re.findall(r"just walk((?: +--?[a-z][^ `#]*(?: +[^-# `][^ `#]*)?)*)", line):
                    seen += 1
                    for option in re.findall(r"(?:^| )(--[a-z][a-z-]*)", call):
                        self.assertIn(option, taken, f"{doc.relative_to(root)}:{n}: just walk {option}, "
                                      f"which tools/walk/local doesn't take")
        self.assertGreater(seen, 3, "found no `just walk` in the docs: the scan is broken")


if __name__ == "__main__":
    unittest.main()
