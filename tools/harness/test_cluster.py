"""Tests of tools/harness/cluster that start no salsa (the check harness.agent-run.unit runs every
test_*.py here): the front sends each connection to the next node in turn, skips one that refuses
it, and logs which node took each (--front-log); nodes-during reads that log for a failure; and
`serve`, on a stand-in for salsa, starts its front on the held socket passed to it and each node on
a port it holds itself, and waits for each node's `listening` line (a held socket accepts before
salsa serve runs): node 1's before it asks for a join token, every node's before `cluster: ready:`;
and `where` names a node's own URL (`--urls`) when it has one."""
from __future__ import annotations

import importlib.machinery
import importlib.util
import json
import os
import select
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent


def load():
    loader = importlib.machinery.SourceFileLoader("salsa_harness_cluster", str(HERE / "cluster"))
    spec = importlib.util.spec_from_loader("salsa_harness_cluster", loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


cluster = load()


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Node:
    """A TCP server that answers each connection with its name."""

    def __init__(self, name: str):
        self.name = name
        self.server = socket.create_server(("127.0.0.1", 0))
        self.port = self.server.getsockname()[1]
        threading.Thread(target=self.serve, daemon=True).start()

    def serve(self) -> None:
        while True:
            try:
                c, _ = self.server.accept()
            except OSError:
                return
            c.sendall(self.name.encode())
            c.close()


def ask(port: int) -> bytes:
    with socket.create_connection(("127.0.0.1", port), timeout=5) as c:
        out = b""
        while chunk := c.recv(64):
            out += chunk
        return out


class FrontLog(unittest.TestCase):
    def test_each_connection_goes_to_the_next_node_skipping_one_that_refuses_and_is_logged_by_node(self):
        with tempfile.TemporaryDirectory() as tmp:
            n1, n3 = Node("one"), Node("three")
            refusing = free_port()  # node 2: nothing listens there
            log = Path(tmp) / "front.jsonl"
            front = cluster.Front(0, [n1.port, refusing, n3.port], log)
            threading.Thread(target=front.serve_forever, daemon=True).start()
            try:
                t0 = time.time()
                got = [ask(front.port) for _ in range(3)]
                t1 = time.time()
            finally:
                front.close()
                n1.server.close()
                n3.server.close()
            self.assertEqual(got, [b"one", b"three", b"three"])
            lines = [json.loads(line) for line in log.read_text().splitlines()]
            self.assertEqual([c["node"] for c in lines], ["n1", "n3", "n3"])
            self.assertTrue(all(isinstance(c["client"], int) and t0 - 1 <= c["t"] <= t1 + 1 for c in lines), lines)
            said = cluster.nodes_during(log, t0 - 1, t1 + 1)
            self.assertIn("n1 took 1, n3 took 2", said)
            self.assertEqual(len(said.splitlines()), 4)  # the counts, then each connection

    def test_nodes_during_says_when_none_was_sent_or_the_log_is_missing(self):
        with tempfile.TemporaryDirectory() as tmp:
            log = Path(tmp) / "front.jsonl"
            log.write_text('{"t": 10.0, "client": 5, "node": "n1"}\nnot json\n{"t": 50.0, "client": 6, "node": null}\n')
            self.assertIn(f"sent no connection on from {cluster.clock(20)} to {cluster.clock(30)}", cluster.nodes_during(log, 20, 30))
            self.assertIn("none (every node refused it) took 1", cluster.nodes_during(log, 40, 60))
            self.assertIn("can't be read", cluster.nodes_during(Path(tmp) / "missing", 0, 1))

    def test_the_nodes_run_salsa_bin_when_it_is_set(self):
        import os
        was = os.environ.get("SALSA_BIN")
        try:
            os.environ["SALSA_BIN"] = "/opt/release/salsa"
            self.assertEqual(cluster.salsa_bin(), "/opt/release/salsa")
            del os.environ["SALSA_BIN"]
            self.assertEqual(cluster.salsa_bin(), str(cluster.ROOT / "target/debug/salsa"))
        finally:
            if was is not None:
                os.environ["SALSA_BIN"] = was


# A stand-in for `salsa`: `node token` prints a token once node 1 has made its instance key, as salsa's
# does, and `serve` listens on the socket passed to it (LISTEN_FDS and LISTEN_PID its own, as salsa
# serve takes one) or else on --listen's port, writes which to STATE/fake-serve, starts for STARTUP s
# (its held socket already accepts meanwhile, as salsa serve's does), then makes node 1's instance key,
# prints its `listening` line and answers each connection with its node's name. The node named in
# FAKE_SALSA_FAILS ends (exit 2) before it listens. A quarter of a second is ample: a cluster that took
# the held socket's accepting for the node's start would say it listens, or ask node 1 for a token, at
# once, before the stand-in's Python has even started.
STARTUP = 0.25
FAKE_SALSA = f"""#!{sys.executable} -I
import json, os, socket, sys, time, tomllib
args = sys.argv[1:]
state = args[args.index("--state-dir") + 1]
key = os.path.join(state, "keys", "instance.key")
if args[:2] == ["node", "token"]:
    if not os.path.exists(key):
        sys.exit(f"salsa node: {{key}} is missing: salsa serve makes the instance key at its start: start this node first")
    print(json.dumps({{"token": "a-token"}}))
    sys.exit(0)
port = int(args[args.index("--listen") + 1].rsplit(":", 1)[1])
with open(args[args.index("--config") + 1], "rb") as f:
    name = tomllib.load(f)["node"]["name"]
held = os.environ.get("LISTEN_PID") == str(os.getpid()) and os.environ.get("LISTEN_FDS") == "2"
server = socket.socket(fileno=3) if held else socket.create_server(("127.0.0.1", port))
with open(os.path.join(state, "fake-serve"), "a") as f:
    f.write(f"{{'held' if held else 'bound'}} {{server.getsockname()[1]}}\\n")
time.sleep({STARTUP})
if os.environ.get("FAKE_SALSA_FAILS") == name:
    sys.exit(2)
if "--join" not in args:
    os.makedirs(os.path.dirname(key), exist_ok=True)
    with open(key, "w") as f:
        f.write("the instance key")
print(json.dumps({{"event": "listening", "url": f"https://127.0.0.1:{{port}}", "pid": os.getpid()}}), flush=True)
while True:
    c, _ = server.accept()
    c.sendall(name.encode())
    c.close()
"""


def start_cluster(tmp: str, nodes: int, env: dict | None = None,
                  existing: bool = False) -> tuple[subprocess.Popen, int, Path]:
    """`cluster serve` of NODES nodes on the stand-in salsa, started through a held front port (as
    global-setup.ts and tools/walk/local start it): its process, the front's port, its state
    (TMP/state, which EXISTING says the caller made)."""
    fake = Path(tmp) / "salsa"
    fake.write_text(FAKE_SALSA)
    fake.chmod(0o755)
    config = Path(tmp) / "salsa.toml"
    config.write_text("")
    state = Path(tmp) / "state"
    state.mkdir(exist_ok=existing)
    held = cluster.held_port.hold()
    proc = held.popen([sys.executable, "-I", str(HERE / "cluster"), "serve", "--nodes", str(nodes), "--state", str(state),
                       "--front", str(held.port), "--config", str(config), "--dev"],
                      stdout=subprocess.PIPE, stderr=subprocess.STDOUT, start_new_session=True,
                      env=dict(os.environ, SALSA_BIN=str(fake), **(env or {})))
    return proc, held.port, state


def read_until(proc: subprocess.Popen, line: bytes, seconds: float = 60) -> tuple[bytes, bool]:
    """What PROC printed until LINE, or until it ended (then False)."""
    said = b""
    deadline = time.monotonic() + seconds
    while line not in said:
        left = deadline - time.monotonic()
        if left <= 0:
            raise AssertionError(f"no {line!r} within {seconds} s: {said.decode(errors='replace')}")
        if select.select([proc.stdout], [], [], left)[0]:
            chunk = os.read(proc.stdout.fileno(), 65536)
            if not chunk:
                return said, False
            said += chunk
    return said, True


def stop_cluster(proc: subprocess.Popen) -> None:
    if proc.poll() is None:
        os.killpg(proc.pid, 15)
        proc.wait(timeout=20)
    proc.stdout.close()


class Serve(unittest.TestCase):
    def test_the_front_takes_the_held_socket_passed_to_it_and_each_node_a_port_held_for_it(self):
        with tempfile.TemporaryDirectory() as tmp:
            proc, front, state = start_cluster(tmp, 3)
            try:
                said, ready = read_until(proc, b"cluster: ready:")
                text = said.decode(errors="replace")
                if not ready:
                    self.fail(f"cluster serve ended ({proc.wait(timeout=20)}): {text}")
                # Node 1 had said it listens before the join token was asked for (salsa's refuses
                # one until node 1 has made its instance key), and every node before ready, though
                # each held socket accepted connections from the start.
                ready_at = text.index("cluster: ready:")
                for i in (1, 2, 3):
                    self.assertLess(text.find(f"[n{i}] node {i} (n{i}):"), ready_at, text)
                    self.assertGreaterEqual(text.find(f"[n{i}] node {i} (n{i}):"), 0, text)
                self.assertEqual(sorted(ask(front) for _ in range(3)), [b"n1", b"n2", b"n3"])
                described = json.loads((state / cluster.DESCRIPTION).read_text())
                self.assertEqual(described["front"]["port"], front)
                for n in described["nodes"]:
                    self.assertNotIn(n["port"], (0, front))
                    self.assertEqual((Path(n["state_dir"]) / "fake-serve").read_text(), f"held {n['port']}\n", n)
            finally:
                stop_cluster(proc)

    def test_a_node_that_ends_before_it_listens_ends_the_start_at_once_by_name(self):
        with tempfile.TemporaryDirectory() as tmp:
            proc, _front, _state = start_cluster(tmp, 2, {"FAKE_SALSA_FAILS": "n2"})
            t0 = time.monotonic()
            try:
                said, ready = read_until(proc, b"cluster: ready:")
                self.assertFalse(ready, said.decode(errors="replace"))
                self.assertEqual(proc.wait(timeout=20), 1)
                self.assertIn("cluster: n2 ended (exit 2) before it listened", said.decode(errors="replace"))
                self.assertLess(time.monotonic() - t0, 30)
            finally:
                stop_cluster(proc)

    def test_a_node_kept_from_an_earlier_run_starts_on_this_build_not_the_bin_that_run_left(self):
        with tempfile.TemporaryDirectory() as tmp:
            state = Path(tmp) / "state"
            node2 = cluster.node_state(state, 2)
            for d in (state, node2):
                (d / "keys").mkdir(parents=True)
                (d / "keys/instance.key").write_text("the instance key")
            # An earlier run's `just dev-restart --node 2 --bin DIR`, DIR since removed.
            (node2 / "dev-restart.bin").write_text(f"{tmp}/gone\n")
            proc, _front, _state = start_cluster(tmp, 2, existing=True)
            try:
                said, ready = read_until(proc, b"cluster: ready:")
                self.assertTrue(ready, said.decode(errors="replace"))
                self.assertNotIn(b"--bin", said)
                self.assertFalse((node2 / "dev-restart.bin").exists())
            finally:
                stop_cluster(proc)

    def test_a_socket_passed_for_another_port_than_the_fronts_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            held = cluster.held_port.hold()
            other = held.port + 1
            proc = held.popen([sys.executable, "-I", str(HERE / "cluster"), "serve", "--nodes", "2", "--state", tmp,
                               "--front", str(other), "--config", "/nonexistent", "--dev"],
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            out = proc.communicate(timeout=30)[0].decode()
            self.assertEqual(proc.returncode, 1, out)
            self.assertIn(f"is on port {other - 1}, not --front {other}", out)


class Where(unittest.TestCase):
    def test_a_node_s_own_url_is_in_where_s_answer_when_the_cluster_gave_it_one(self):
        with tempfile.TemporaryDirectory() as d:
            env = {"XDG_STATE_HOME": d, "SALSA_SLOT": "4"}
            state = cluster.recipe_state(False, env)
            state.mkdir()
            nodes = [(8543, Path(d) / "n1"), (8582, Path(d) / "n2")]
            for urls in (True, False):
                (state / cluster.DESCRIPTION).write_text(json.dumps(cluster.describe(True, None, 8548, nodes, urls)))
                out = subprocess.run([sys.executable, "-I", str(HERE / "cluster"), "where", "2"], capture_output=True,
                                     text=True, env={**os.environ, **env}, check=True).stdout
                got = json.loads(out)
                self.assertEqual(got["port"], 8582)
                if urls:
                    self.assertEqual(got["own_url"], cluster.own_url(2, 8582))
                else:
                    self.assertNotIn("own_url", got)


if __name__ == "__main__":
    unittest.main()
