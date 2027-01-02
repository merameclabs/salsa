#!/usr/bin/env python3
"""The relay, black-box: any node answers for a session another node holds. Two `salsa serve
--dev` on one SQLite store (`[store] path`), node 2 joined with a token, and a test
sshd (`dev-ssh`). With `--postgres` (under `tools/pg-scratch run`) the store is a Postgres database:
cluster.py's `use_store`.

1. A terminal opened at node 1 (`salsa-dev bench relay`) resumes at node 2, carried to node 1 over
   the relay with its screen as it was, and echoes what is typed, then is held through node 2.
2. Node 2's live sessions list it (node 1's session, from the store), with who is attached as node
   1 lists them: the page held through node 2, in control (asked of node 1 over a link, `POST
   /cluster/live`). A file sent to its target through node 2 comes back through node 2, the same
   bytes.
3. A request that says it is relayed (`salsa-relay`), on a connection no node's hello proved, is
   refused 403 `not_a_node`; so is `POST /cluster/live` on one.
4. An admin's end of it through node 2 ends it on node 1: the page held through node 2 hears
   `Closed { ended_by_admin }` within 2 s. A terminal closed by its page through node 2 is closed
   on node 1 (`session.closed` `client_closed`) within 2 s.
5. Another terminal held through node 2; node 1 killed (kill -9 of its `salsa serve`): the page
   hears `Closed { node_lost }` from node 2 within 5 s, not left to time out.

With `--measure` (the measure line, on main): a test VNC desktop too, and `bench relay`
on both with more samples, old and new alternately (direct, relayed, …), and an agent's MCP
`observe` of the desktop at node 1 and through node 2 alternately; it prints
the report as JSON: what the relay adds to a keystroke's echo and to an observe at p50, and the
load beside it.

Every wait has a deadline. It prints `ok: …` lines, or `FAIL: …` and exits 1.
"""

from __future__ import annotations

import http.client
import importlib.machinery
import importlib.util
import json
import os
import shutil
import signal
import ssl
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent


def cluster_module():
    loader = importlib.machinery.SourceFileLoader("salsa_cluster_check", str(HERE / "cluster.py"))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


C = cluster_module()
Fail, run, wait_for, SALSA, SALSA_DEV = C.Fail, C.run, C.wait_for, C.SALSA, C.SALSA_DEV


def request(node, method: str, path: str, body: bytes | None = None,
            headers: dict | None = None) -> tuple[int, bytes]:
    conn = http.client.HTTPSConnection("127.0.0.1", node.port, timeout=30,
                                       context=ssl._create_unverified_context())
    try:
        conn.request(method, path, body=body, headers=headers or {})
        answer = conn.getresponse()
        return answer.status, answer.read()
    finally:
        conn.close()


class Held:
    """`salsa-dev bench relay` with a terminal opened at node 1 and held through node 2."""

    def __init__(self, n1, n2, samples: int = 5, hold_s: int = 30):
        self.proc = subprocess.Popen(
            [SALSA_DEV, "bench", "relay", "--direct", n1.url, "--via", n2.url, "--insecure",
             "--terminal", "dev-ssh", "--rounds", "1", "--samples", str(samples), "--hold-s", str(hold_s)],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, stdin=subprocess.DEVNULL, text=True,
            start_new_session=True)
        line = self.proc.stdout.readline()
        if not line:
            raise Fail(f"bench relay ended before it held its terminal: {self.proc.stderr.read()[-1500:]}")
        self.session = json.loads(line)["held"]

    def report(self, within: float, since: float) -> tuple[dict, float]:
        """The bench's report once its session ends, and how long that took from SINCE (monotonic)."""
        try:
            out, err = self.proc.communicate(timeout=within + 30)
        except subprocess.TimeoutExpired:
            self.stop()
            raise Fail("bench relay didn't end")
        took = time.monotonic() - since
        if self.proc.returncode != 0:
            raise Fail(f"bench relay exited {self.proc.returncode}: {err[-1500:]}")
        return json.loads(out.strip().splitlines()[-1]), took

    def stop(self) -> None:
        if self.proc.poll() is None:
            os.killpg(self.proc.pid, signal.SIGKILL)
            self.proc.wait()


def measure(n1, n2) -> dict:
    """bench relay on a terminal and a desktop, direct and relayed alternately; and an agent's
    observe of the desktop at node 1 and through node 2 alternately."""
    p = run(SALSA_DEV, "bench", "relay", "--direct", n1.url, "--via", n2.url, "--insecure",
            "--terminal", "dev-ssh", "--desktop", "dev-vnc", "--rounds", "3", "--samples", "60",
            "--observe", "dev-vnc", "--agent-file", str(n1.state / "dev-agent.json"),
            "--via-agent-file", str(n2.state / "dev-agent.json"), timeout=600)
    report = json.loads(p.stdout.strip().splitlines()[-1])
    print(p.stderr.strip(), file=sys.stderr)
    return report


def main() -> int:
    argv = sys.argv[1:]
    measuring = "--measure" in argv
    C.use_store([a for a in argv if a != "--measure"])
    w = Path(tempfile.mkdtemp(prefix="cluster-relay-", dir=os.environ.get("GATE_TMP")))
    started: list = []
    procs: list = []
    held: list[Held] = []
    status = 1
    try:
        store = w / "shared/salsa.db"
        store.parent.mkdir()
        first = w / "node1"
        first.mkdir(mode=0o700)
        ca = run(SALSA, "ca", "show", "--state-dir", str(first)).stdout
        (w / "user-ca.pub").write_text(ca)
        sshd = subprocess.Popen([SALSA_DEV, "testenv", "sshd", "--json", "--user-ca", str(w / "user-ca.pub"),
                                 "--target", "dev-ssh"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                stdin=subprocess.DEVNULL, text=True, start_new_session=True)
        procs.append(sshd)
        info = json.loads(sshd.stdout.readline())
        target = ("[[target]]\nname = \"dev-ssh\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\n"
                  f"port = {info['port']}\nuser = {json.dumps(info['user'])}\n"
                  f"host_key_sha256 = {json.dumps(info['host_key_sha256'])}\n")
        if measuring:
            vnc = subprocess.Popen([SALSA_DEV, "testenv", "vnc", "--json", "--size", "800x600"],
                                   stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL,
                                   text=True, start_new_session=True)
            procs.append(vnc)
            desk = json.loads(vnc.stdout.readline())
            target += (f"\n[[target]]\nname = \"dev-vnc\"\nkind = \"vnc\"\nhost = \"127.0.0.1\"\n"
                       f"port = {desk['port']}\n")
        n1, n2 = C.Node(w, 1, store, target), C.Node(w, 2, store, target)
        started += [n1, n2]
        n1.start()
        n1.ready()
        n2.start_args = ["--join", C.join_token(n1.state)]
        n2.start()
        n2.ready()

        if measuring:
            print(json.dumps(measure(n1, n2)))
            status = 0
            return status

        # 1. Opened at node 1, resumed and held through node 2.
        h = Held(n1, n2)
        held.append(h)
        print(f"ok: a terminal opened at node 1 resumed through node 2 with its screen, and echoes ({h.session})")

        # 2. Node 2 lists it; a file goes and comes back through node 2.
        status_code, body = request(n2, "GET", "/api/v1/live-sessions")
        items = json.loads(body).get("items", []) if status_code == 200 else []
        mine = [i for i in items if i["id"] == h.session]
        if not mine or mine[0]["kind"] != "terminal" or mine[0]["target"] != "dev-ssh":
            raise Fail(f"node 2's live sessions ({status_code}) don't list node 1's terminal: {body[:600]!r}")
        status_code, body = request(n1, "GET", "/api/v1/live-sessions")
        there = [i for i in json.loads(body).get("items", []) if i["id"] == h.session] if status_code == 200 else []
        people = mine[0]["participants"]
        if not there or people != there[0]["participants"] or not any(p["role"] == "controller" for p in people or []):
            raise Fail(f"who is attached to node 1's terminal, as node 2 lists it: {people!r}; as node 1 does: "
                       f"{there[0]['participants'] if there else None!r}")
        print(f"ok: node 2's live sessions list node 1's terminal, with who is attached as node 1 says: {people!r}")
        path = w / "relayed.txt"
        sent = os.urandom(3000)
        q = f"/api/v1/live-sessions/{h.session}/file?path={path}"
        status_code, body = request(n2, "POST", q, body=sent, headers={"content-type": "application/octet-stream"})
        if status_code != 200:
            raise Fail(f"a file sent through node 2: {status_code} {body[:400]!r}")
        status_code, got = request(n2, "GET", q)
        if status_code != 200 or got != sent:
            raise Fail(f"the file fetched back through node 2: {status_code}, {len(got)} bytes")
        print("ok: a file sent to the session's target through node 2 comes back through node 2, the same bytes")

        # 3. Relayed, with no node's hello.
        status_code, body = request(n1, "GET", "/version", headers={"salsa-relay": "192.0.2.1:1"})
        if status_code != 403 or json.loads(body).get("error") != "not_a_node":
            raise Fail(f"a relayed request with no node's hello: {status_code} {body[:300]!r}")
        status_code, body = request(n1, "POST", "/cluster/live", body=json.dumps({"sessions": [h.session]}).encode(),
                                    headers={"content-type": "application/json"})
        if status_code != 403 or json.loads(body).get("error") != "not_a_node":
            raise Fail(f"who is attached, asked with no node's hello: {status_code} {body[:300]!r}")
        print("ok: a relayed request on a connection no node's hello proved is refused 403 not_a_node, "
              "and so is who is attached")

        # 4. Ended by an admin through node 2.
        at = time.monotonic()
        status_code, body = request(n2, "POST", f"/api/v1/admin/live-sessions/{h.session}/end")
        if status_code != 204:
            raise Fail(f"an admin's end through node 2: {status_code} {body[:300]!r}")
        report, took = h.report(2, at)
        if report.get("closed") != "ended_by_admin" or took > 2:
            raise Fail(f"the held page after an admin's end through node 2: {report.get('closed')} after {took:.2f} s")
        print(f"ok: an admin's end through node 2 ended it on node 1: the page heard ended_by_admin {took:.2f} s later")
        p = run(SALSA_DEV, "bench", "relay", "--direct", n1.url, "--via", n2.url, "--insecure",
                "--terminal", "dev-ssh", "--rounds", "1", "--samples", "3", timeout=120)
        at = time.monotonic()
        closed = json.loads(p.stdout.strip().splitlines()[-1])["terminal"]["session"]

        def closed_on_n1() -> bool:
            return any(e["action"] == "session.closed" and e["subject"] == closed
                       and (e.get("detail") or {}).get("reason") == "client_closed" for e in C.audit(n1.state))
        wait_for(2, "the terminal closed through node 2 closed on node 1", closed_on_n1)
        print(f"ok: a terminal closed by its page through node 2 was closed on node 1 within {time.monotonic() - at:.2f} s")

        # 5. Node 1 gone.
        h = Held(n1, n2)
        held.append(h)
        at = time.monotonic()
        n1.kill(signal.SIGKILL)
        report, took = h.report(5, at)
        if report.get("closed") != "node_lost" or took > 5:
            raise Fail(f"the page held through node 2 once node 1 was killed: {report.get('closed')} after {took:.2f} s")
        print(f"ok: node 1 killed: the page held through node 2 heard node_lost {took:.2f} s later")
        status = 0
    except Fail as e:
        print(f"FAIL: {e}")
        for node in started:
            print(f"--- node {node.i} ({node.state.name}):\n{node.tail()}")
    finally:
        for h in held:
            h.stop()
        for node in started:
            node.kill(signal.SIGTERM)
        for p in procs:
            if p.poll() is None:
                os.killpg(p.pid, signal.SIGTERM)
                p.wait()
        shutil.rmtree(w, ignore_errors=True)
    return status


if __name__ == "__main__":
    sys.exit(main())
