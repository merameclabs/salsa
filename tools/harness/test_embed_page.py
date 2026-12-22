"""Tests of tools/harness/embed-page: the page of a session's own on the origin `just dev-embed`
lists for it. A state directory stands in for the recipe's (its dev-embed-page, an agent file with
a key, and a port that accepts where the server would be), so no Salsa runs: what the backend's
routes answer is the plain example's, and the e2e suite's (checks/harness/gate.sh's
`agent-run.unit` runs every test_*.py here)."""

import base64
import errno
import hashlib
import importlib.machinery
import importlib.util
import io
import json
import os
import re
import signal
import socket
import subprocess
import sys
import tempfile
import unittest
import urllib.error
import urllib.request
from unittest import mock
from pathlib import Path

from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric import ec

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
TOOL = HERE / "embed-page"

sys.path.insert(0, str(ROOT / "tools"))
import held_port  # noqa: E402  (tools/held_port.py: its pick below the ephemeral range)

INDEX = """<!doctype html>
<html><head>
<script type="importmap">{"imports": {"@salsa/elements": "/node_modules/@salsa/elements/dist/salsa-elements.js"}}</script>
<script type="module" src="/a/b.js"></script>
<style>body { margin: 0; }</style>
</head><body><p>one</p><script type="module">import '@salsa/elements';</script></body></html>
"""


def module():
    loader = importlib.machinery.SourceFileLoader("salsa_embed_page", str(TOOL))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    m = importlib.util.module_from_spec(spec)
    loader.exec_module(m)
    return m


def sha(text: str) -> str:
    return f"'sha256-{base64.b64encode(hashlib.sha256(text.encode()).digest()).decode()}'"


# How many ports Serving.start tries before a port taken each time fails the test.
PICKS = 5


class State:
    """What `just dev-embed` leaves in its state directory, as far as embed-page reads it."""

    def __init__(self, test: unittest.TestCase, listed: bool = True, server: bool = True) -> None:
        tmp = tempfile.TemporaryDirectory()
        test.addCleanup(tmp.cleanup)
        self.dir = Path(tmp.name) / "state"
        self.dir.mkdir()
        self.page = Path(tmp.name) / "page"
        self.page.mkdir()
        (self.page / "index.html").write_text(INDEX, encoding="utf-8")
        self.listener = socket.socket()
        test.addCleanup(self.listener.close)
        self.listener.bind(("127.0.0.1", 0))
        if server:
            self.listener.listen()
        self.authority = f"127.0.0.1:{self.listener.getsockname()[1]}"
        self.write_agent()
        self.listed = listed
        self.pick()

    def pick(self) -> None:
        """A port for the page, listed as `just dev-embed` lists its origin."""
        # Let go: embed-page binds the port its state directory lists, so a start on it is made
        # again on another port when it was taken meanwhile (Serving.start).
        self.port = held_port.pick()
        self.url = f"http://localhost:{self.port}"
        if self.listed:
            (self.dir / "dev-embed-page").write_text(self.url + "\n", encoding="utf-8")

    def write_agent(self) -> None:
        """The agent file and its key, as a `--dev` server writes them when it starts."""
        key = ec.generate_private_key(ec.SECP256R1()).private_bytes(
            serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8, serialization.NoEncryption())
        path = self.dir / "dev-agent-key.pem"
        path.touch(0o600)
        path.write_bytes(key)
        agent = {"url": f"https://{self.authority}", "principal": "dev", "key_file": path.name}
        (self.dir / "dev-agent.json").write_text(json.dumps(agent), encoding="utf-8")


def run(*args: str, stdin: str | None = None, env: dict[str, str] | None = None) -> subprocess.CompletedProcess:
    return subprocess.run([sys.executable, "-I", str(TOOL), *args], capture_output=True, text=True, input=stdin, timeout=60,
                          env=env if env is not None else os.environ)


def get(url: str, headers: dict[str, str] | None = None, data: bytes | None = None) -> tuple[int, dict[str, str], bytes]:
    request = urllib.request.Request(url, headers=headers or {}, data=data)
    try:
        with urllib.request.urlopen(request, timeout=30) as r:
            return r.status, dict(r.headers), r.read()
    except urllib.error.HTTPError as e:
        with e:
            return e.code, dict(e.headers), e.read()


class Serving(unittest.TestCase):
    def start(self, state: State, *args: str) -> subprocess.Popen:
        """embed-page on STATE's listed port, once it listens: started again on another port when
        that one was taken after it was picked (it binds the port itself)."""
        for pick in range(1, PICKS + 1):
            p = subprocess.Popen([sys.executable, "-I", str(TOOL), str(state.page), "--state-dir", str(state.dir), *args],
                                 stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)

            def stop(p: subprocess.Popen = p) -> None:
                if p.poll() is None:
                    p.kill()
                p.communicate()

            self.addCleanup(stop)
            self.first = p.stdout.readline()  # printed once it listens
            if self.first or pick == PICKS:
                break
            p.wait(timeout=30)
            said = p.stderr.read()
            if f"embed-page: {state.url} can't be served ([Errno {errno.EADDRINUSE}] " not in said:
                self.fail(f"embed-page exited ({p.returncode}) before it listened: {said}")
            print(f"test_embed_page: 127.0.0.1:{state.port} was taken by another process after it was picked; "
                  "starting embed-page again on another port", file=sys.stderr)
            state.pick()
        self.assertTrue(self.first.startswith(f"embed-page: {state.url}/ is {state.page.resolve()}, "), (self.first, p.poll()))
        return p

    def test_the_directory_as_it_is_at_each_request(self):
        s = State(self)
        self.start(s)
        self.assertIn(f"as the dev principal of https://{s.authority} (targets dev-* embed-* prod-ssh)", self.first)
        status, headers, body = get(s.url + "/")
        self.assertEqual((status, headers["Content-Type"], body.decode()), (200, "text/html; charset=utf-8", INDEX))
        # The plain example's policy, for Salsa's authority, with the page's import map and its own
        # inline script and style by their hashes (a script with src has none).
        policy = headers["Content-Security-Policy"]
        scripts = re.search(r"script-src ([^;]+);", policy).group(1).split()
        self.assertEqual(sorted(scripts), sorted(["'self'", "'wasm-unsafe-eval'", sha(re.search(r'importmap">(.*?)</script>', INDEX).group(1)),
                                                  sha("import '@salsa/elements';")]))
        self.assertIn(f"style-src 'self' {sha('body { margin: 0; }')};", policy)
        self.assertIn(f"connect-src 'self' wss://{s.authority} https://{s.authority};", policy)
        self.assertIn("require-trusted-types-for 'script'; trusted-types salsa", policy)
        # An edit shows at the next request, its policy too; and a file made since.
        (s.page / "index.html").write_text("<p>two</p><script>go()</script>", encoding="utf-8")
        status, headers, body = get(s.url + "/")
        self.assertEqual((status, body), (200, b"<p>two</p><script>go()</script>"))
        self.assertIn(f"script-src 'self' {sha('go()')} 'wasm-unsafe-eval';", headers["Content-Security-Policy"])
        self.assertIn("style-src 'self';", headers["Content-Security-Policy"])
        for path, text in (("a/b.js", "b()"), ("node_modules/@salsa/elements/dist/x.wasm", "w"), ("second.html", "<p>2</p>"),
                           ("sub/index.html", "<p>sub</p>"), ("api/targets", "mine"), ("data.bin", "d")):
            (s.page / path).parent.mkdir(parents=True, exist_ok=True)
            (s.page / path).write_text(text, encoding="utf-8")
        seen = {p: get(f"{s.url}/{p}") for p in ("a/b.js", "node_modules/@salsa/elements/dist/x.wasm", "second", "sub", "sub/", "data.bin")}
        self.assertEqual({p: (a[0], a[1]["Content-Type"], a[2].decode()) for p, a in seen.items()}, {
            "a/b.js": (200, "text/javascript", "b()"),
            "node_modules/@salsa/elements/dist/x.wasm": (200, "application/wasm", "w"),
            "second": (200, "text/html; charset=utf-8", "<p>2</p>"),
            "sub": (200, "text/html; charset=utf-8", "<p>sub</p>"),
            "sub/": (200, "text/html; charset=utf-8", "<p>sub</p>"),
            "data.bin": (200, "application/octet-stream", "d"),
        })
        self.assertIn("Content-Security-Policy", seen["second"][1])
        self.assertEqual(seen["a/b.js"][1]["Cache-Control"], "no-store")
        # The backend's routes are the plain example's, and come before a file of the directory:
        # from another page they are refused.
        for path, data in (("/api/targets", None), ("/tickets", b"{}")):
            status, _, body = get(s.url + path, {"Origin": "http://localhost:1"}, data)
            self.assertEqual((status, json.loads(body)["error"]["message"]), (403, "requests come from this page only"), path)
        # Nothing outside the directory, and no file that isn't there.
        (s.page.parent / "secret.txt").write_text("no", encoding="utf-8")
        for path in ("/../secret.txt", "/%2e%2e/secret.txt", "/a/..%2f..%2fsecret.txt", "/a/%2e%2e/%2e%2e/secret.txt", "/nope.js", "/a"):
            with socket.create_connection(("127.0.0.1", s.port)) as c:  # the path as written
                c.sendall(f"GET {path} HTTP/1.0\r\n\r\n".encode())
                answer = b"".join(iter(lambda: c.recv(65536), b""))
            self.assertTrue(answer.startswith(b"HTTP/1.0 404 "), (path, answer))
        # The page removed under it: said, not the page as it was; back when the file is.
        (s.page / "index.html").unlink()
        status, _, body = get(s.url + "/")
        self.assertEqual((status, json.loads(body)["error"]["message"]), (404, f"{s.page.resolve()} has no index.html now"))
        (s.page / "index.html").write_text("back", encoding="utf-8")
        self.assertEqual(get(s.url + "/")[2], b"back")

    def test_a_port_taken_after_its_pick_is_served_on_another(self):
        s = State(self)
        taken, was = socket.socket(), s.port
        self.addCleanup(taken.close)
        taken.bind(("127.0.0.1", was))
        taken.listen()
        with mock.patch("sys.stderr", new_callable=io.StringIO) as said:
            self.start(s)
        self.assertNotEqual(s.port, was)
        self.assertGreaterEqual(s.port, 20000)
        self.assertIn(f"test_embed_page: 127.0.0.1:{was} was taken by another process after it was picked; "
                      "starting embed-page again on another port", said.getvalue())
        self.assertEqual((s.dir / "dev-embed-page").read_text(encoding="utf-8"), s.url + "\n")
        self.assertEqual(get(s.url + "/")[0], 200)

    def test_a_second_one_is_refused_and_sigterm_ends_it(self):
        s = State(self)
        p = self.start(s, "--target", "dev-ssh", "--target", "lab-*")
        self.assertIn("(targets dev-ssh lab-*)", self.first)
        again = run(str(s.page), "--state-dir", str(s.dir))
        self.assertEqual((again.returncode, again.stdout), (1, ""))
        self.assertIn(f"embed-page: {s.url} can't be served", again.stderr)
        self.assertIn(f"is an embed-page running on it already? (ss -ltnp 'sport = :{s.port}' names who)", again.stderr)
        self.assertEqual(get(s.url + "/")[0], 200)  # the first one, still
        p.send_signal(signal.SIGTERM)
        self.assertEqual((p.wait(timeout=30), p.stderr.read()), (0, ""))
        with socket.socket() as free:  # no one listens there now
            free.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            free.bind(("127.0.0.1", s.port))

    def test_what_it_refuses_before_it_serves(self):
        s = State(self, listed=False)
        env = {k: v for k, v in os.environ.items() if k not in ("SALSA_SLOT", "SALSA_STATE_DIR", "XDG_STATE_HOME")}
        # No just dev-embed on the state directory: named, with how to start one.
        p = run(str(s.page), "--state-dir", str(s.dir))
        self.assertEqual((p.returncode, p.stdout), (1, ""))
        self.assertIn(f"embed-page: no just dev-embed runs on {s.dir} (it has no dev-embed-page): start it", p.stderr)
        # The state directory: SALSA_STATE_DIR, else the slot's under XDG_STATE_HOME.
        for more, where in (({"SALSA_STATE_DIR": "/x/y"}, "/x/y"), ({"XDG_STATE_HOME": "/x"}, "/x/salsa"),
                            ({"XDG_STATE_HOME": "/x", "SALSA_SLOT": "2"}, "/x/salsa-slot2"),
                            ({"HOME": "/h", "SALSA_SLOT": "1"}, "/h/.local/state/salsa-slot1")):
            self.assertIn(f"no just dev-embed runs on {where} ", run(str(s.page), env={**env, **more}).stderr, more)
        # What the file holds isn't an origin.
        (s.dir / "dev-embed-page").write_text("https://example.test\n", encoding="utf-8")
        p = run(str(s.page), "--state-dir", str(s.dir))
        self.assertEqual(p.returncode, 1)
        self.assertIn("holds 'https://example.test', not an origin http://localhost:PORT", p.stderr)
        (s.dir / "dev-embed-page").write_text(s.url + "\n", encoding="utf-8")
        # A directory with no page, or none at all; and no directory named.
        (s.page / "index.html").unlink()
        for d in (s.page, s.page / "none"):
            p = run(str(d), "--state-dir", str(s.dir))
            self.assertEqual((p.returncode, p.stdout), (1, ""))
            self.assertIn(f"embed-page: {d} has no index.html", p.stderr)
        p = run("--state-dir", str(s.dir))
        self.assertEqual(p.returncode, 2)
        self.assertIn("embed-page: which directory?", p.stderr)
        # The file left by a recipe that was killed: no server answers where the agent file says.
        gone = State(self, server=False)
        p = run(str(gone.page), "--state-dir", str(gone.dir))
        self.assertEqual((p.returncode, p.stdout), (1, ""))
        self.assertIn(f"embed-page: no server answers at https://{gone.authority} ", p.stderr)
        # No agent file at all.
        (gone.dir / "dev-agent.json").unlink()
        p = run(str(gone.page), "--state-dir", str(gone.dir))
        self.assertEqual(p.returncode, 1)
        self.assertIn("embed-page: the dev principal's agent file can't be used (", p.stderr)
        self.assertIn(f"is just dev-embed running on {gone.dir}?", p.stderr)
        self.assertNotIn("Traceback", p.stderr)


class TheRecipesOrigin(unittest.TestCase):
    """`just dev-embed` lists the origin through `--list-origin`, on embed-hosts.ts's table."""

    def table(self) -> str:
        p = subprocess.run(["node", str(ROOT / "web/tests/e2e/embed-hosts.ts"), "toml", "--plain", "8453", "--react", "8454", "--iframe", "8463"],
                           capture_output=True, text=True, timeout=60)
        self.assertEqual((p.returncode, p.stderr), (0, ""))
        return p.stdout

    def test_the_origin_is_added_to_the_hosts_table(self):
        table = self.table()
        p = run("--list-origin", "8473", stdin=table)
        self.assertEqual((p.returncode, p.stderr), (0, ""))
        self.assertEqual(p.stdout, table.replace('"http://localhost:8463"]', '"http://localhost:8463", "http://localhost:8473"]'))
        self.assertEqual(p.stdout.count("http://localhost:8473"), 1)
        import tomllib
        self.assertEqual(tomllib.loads(p.stdout)["embed"], {
            "origins": [f"http://localhost:{n}" for n in (8453, 8454, 8463, 8473)], "principals": ["dev"]})
        self.assertEqual(run("--list-origin", "8473", stdin=p.stdout).stdout, p.stdout)  # there already
        # A table it can't add to fails the recipe, with nothing printed.
        for bad in ("", "[embed]\nprincipals = []\n", table + table):
            p = run("--list-origin", "8473", stdin=bad)
            self.assertEqual((p.returncode, p.stdout), (1, ""))
            self.assertIn("embed-page: --list-origin: stdin has no one `origins = [...]` line", p.stderr)
        self.assertEqual(run("--list-origin", "0", stdin=table).returncode, 1)

    def test_the_recipe_the_tool_and_the_readme_name_one_port(self):
        justfile = (ROOT / "justfile").read_text(encoding="utf-8")
        self.assertIn("port_embed_page := `echo $((8473 + ${SALSA_SLOT:-0} * 100))`", justfile)
        self.assertIn('tools/harness/embed-page --list-origin {{ port_embed_page }} <"$tmp/embed.toml" >>"$tmp/salsa.toml"', justfile)
        self.assertIn('echo "http://localhost:{{ port_embed_page }}" >"$state/dev-embed-page"', justfile)
        self.assertIn("http://localhost:8473", module().__doc__)
        readme = (HERE / "README.md").read_text(encoding="utf-8")
        self.assertIn("$H/embed-page $D", readme)
        self.assertIn("http://localhost:8473/", readme)


if __name__ == "__main__":
    unittest.main()
