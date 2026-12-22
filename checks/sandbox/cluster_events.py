#!/usr/bin/env python3
"""Embed events, black-box: the embed kit's events stream is the store's, so whichever node serves
a follower, it has what happened on every node, each event once. Two `salsa serve --dev` on one
SQLite store (`[store] path`), node 2 joined with a token, `[embed]` listing `dev` (the
embedder that follows its stream, `GET /api/v1/embed/events`), and a test sshd as two targets: `box`,
and `held` (tagged prod: policy holds its commands). With `--postgres` (under `tools/pg-scratch run`)
the store is a Postgres database: cluster.py's `use_store`.

1. A run on node 1 (tools/harness/agent-run, the fake vendor) holds its command, which is confirmed
   at node 2, and ends done. A follower that asks node 1 and node 2 in turn, each time with the
   `after` the last answer gave, has the run's session started and ended once each, its confirmation
   pending once (the approval node 2's Inbox listed) and its states to done, with no `seq` twice,
   each above the last, and never `missed`. A stream read from its start at node 2 alone has each of
   them once too.
2. An agent session open on node 2 (`box`) and one on node 1 (`held`, its call held), then node 1
   restarted (SIGTERM, then its start again): the follower's `after` from before the restart is
   `missed` at node 2, as one server's restart is, and the answer's `sessions` has node 2's session
   and not node 1's. From that answer's `after` on, node 1 says nothing missed.

Every wait has a deadline. It prints `ok: …` lines, or `FAIL: …` and exits 1.
"""

from __future__ import annotations

import importlib.machinery
import importlib.util
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent


def cluster_module():
    loader = importlib.machinery.SourceFileLoader("salsa_cluster_check", str(HERE / "cluster.py"))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


C = cluster_module()
Fail, run, wait_for, SALSA, SALSA_DEV, AGENT_RUN = C.Fail, C.run, C.wait_for, C.SALSA, C.SALSA_DEV, C.AGENT_RUN
EMBED = '[embed]\norigins = ["https://embedder.example"]\nprincipals = ["dev"]\n'


def mcp_call(node, target: str, cmd: str) -> dict:
    """The dev agent's `shell_run` of CMD on TARGET through NODE (its session opened there): its result."""
    p = run(SALSA_DEV, "mcp", "call", "--dev", "--state-dir", str(node.state), "--insecure", "--open", target,
            "shell_run", json.dumps({"cmd": cmd}), timeout=90)
    return json.loads(p.stdout)


def stream(A, node, query: str) -> tuple[int, dict]:
    """`GET /api/v1/embed/events?QUERY` at NODE as its dev agent (the embedder `[embed]` lists), with
    a token and a proof of its own (`salsa-dev agent headers`): its status and answer."""
    url = f"{node.url}/api/v1/embed/events"
    p = run(SALSA_DEV, "agent", "headers", "--agent-file", str(node.state / "dev-agent.json"), "--insecure",
            "--method", "GET", "--url", url, timeout=60)
    headers = {}
    for line in p.stdout.splitlines():
        name, colon, value = line.partition(":")
        if colon:
            headers[name.strip().lower()] = value.strip()
    status, raw = A.request(node.url, "GET", f"/embed/events?{query}", None, headers)
    try:
        return status, json.loads(raw)
    except ValueError:
        return status, {"text": raw[:400].decode("utf-8", "replace")}


class Follower:
    """dev's events stream, read with the `after` each answer gives: every event it read, in order."""

    def __init__(self, A):
        self.A = A
        self.after: int | None = None
        self.events: list[dict] = []

    def read(self, node, wait_ms: int = 0) -> dict:
        query = f"wait_ms={wait_ms}" + ("" if self.after is None else f"&after={self.after}")
        status, doc = stream(self.A, node, query)
        if status != 200:
            raise Fail(f"node {node.i}'s stream ({query}): {status} {json.dumps(doc)[:400]}")
        return doc

    def follow(self, node, wait_ms: int = 500) -> dict:
        """One read at NODE that must miss nothing: its events added, its `after` taken."""
        doc = self.read(node, wait_ms)
        if doc["missed"]:
            raise Fail(f"node {node.i}'s stream said missed after {self.after}: {json.dumps(doc)[:600]}")
        self.take(doc)
        return doc

    def take(self, doc: dict) -> None:
        self.events += doc["events"]
        self.after = doc["after"]

    def until(self, nodes, seconds: float, what: str, test) -> None:
        """Reads at each of NODES in turn until TEST holds over the events read."""
        turn = [0]

        def step() -> bool:
            node = nodes[turn[0] % len(nodes)]
            turn[0] += 1
            self.follow(node)
            return test(self.events)
        wait_for(seconds, what, step)


def once(events: list[dict], **want) -> list[dict]:
    return [e for e in events if all(e.get(k) == v for k, v in want.items())]


def main() -> int:
    C.use_store(sys.argv[1:])
    A = C.agent_run_module()
    w = Path(tempfile.mkdtemp(prefix="cluster-events-", dir=os.environ.get("GATE_TMP")))
    started: list = []
    procs: list = []
    run_json: Path | None = None
    failed_stop, status = False, 1
    try:
        store = w / "shared/salsa.db"
        store.parent.mkdir()
        first = w / "node1"
        first.mkdir(mode=0o700)
        ca = run(SALSA, "ca", "show", "--state-dir", str(first)).stdout
        (w / "user-ca.pub").write_text(ca)
        sshd = subprocess.Popen([SALSA_DEV, "testenv", "sshd", "--json", "--user-ca", str(w / "user-ca.pub"),
                                 "--target", "box", "--target", "held"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                stdin=subprocess.DEVNULL, text=True, start_new_session=True)
        procs.append(sshd)
        info = json.loads(sshd.stdout.readline())
        target = "".join(
            f"[[target]]\nname = \"{name}\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = {info['port']}\n"
            f"user = {json.dumps(info['user'])}\nhost_key_sha256 = {json.dumps(info['host_key_sha256'])}\n{tags}\n"
            for name, tags in (("box", ""), ("held", "tags = [\"prod\"]\n")))
        n1, n2 = C.Node(w, 1, store, target, EMBED), C.Node(w, 2, store, target, EMBED)
        started += [n1, n2]
        n1.start()
        n1.ready()
        n2.start_args = ["--join", C.join_token(n1.state)]
        n2.start()
        n2.ready()

        # Where the follower starts: node 2's stream now.
        f = Follower(A)
        f.take(f.read(n2))

        # 1. A run on node 1, held, confirmed at node 2, done; followed at node 1 and node 2 in turn.
        ran = w / "ran"
        p = run(sys.executable, "-I", str(AGENT_RUN), "held", "Append a line", "--url", n1.url,
                "--", "shell", f"echo once >> {ran}", "say", "It ran.", "done", timeout=120)
        run_json = w / "run.json"
        run_json.write_text(p.stdout)
        run_id = json.loads(p.stdout)["run"]
        f.until([n1, n2], 60, "the run's confirmation pending, in the stream",
                lambda ev: once(ev, type="confirmation.pending", run=run_id))
        ap = once(f.events, type="confirmation.pending", run=run_id)[0]["approval"]
        status_code, decided = A.api(n2.url, "POST", f"/me/approvals/{ap}", {"decision": "confirm"})
        if status_code != 200 or decided.get("status") != "confirmed":
            raise Fail(f"the confirmation at node 2: {status_code} {json.dumps(decided)[:400]}")
        f.until([n2, n1], 60, "the run done and its session ended, in the stream",
                lambda ev: once(ev, type="run.state", run=run_id, state="done")
                and once(ev, type="session.ended", run=run_id))
        f.follow(n2, 0)
        f.follow(n1, 0)
        seqs = [e["seq"] for e in f.events]
        if seqs != sorted(set(seqs)):
            raise Fail(f"the follower read a seq twice, or out of order: {seqs}")

        def all_once(events: list[dict], where: str) -> None:
            for kind in ("session.started", "session.ended", "confirmation.pending"):
                got = once(events, type=kind, run=run_id)
                if len(got) != 1:
                    raise Fail(f"{where}: the run's {kind} {len(got)} times: {json.dumps(events)[:1500]}")
            if once(events, type="confirmation.pending", run=run_id)[0]["approval"] != ap:
                raise Fail(f"{where}: the confirmation isn't {ap}")
            states = [e["state"] for e in once(events, type="run.state", run=run_id)]
            if "waiting" not in states or states[-1] != "done" or any(a == b for a, b in zip(states, states[1:])):
                raise Fail(f"{where}: the run's states {states}")
        all_once(f.events, "the follower at node 1 and node 2 in turn")
        fresh = Follower(A).read(n2)
        all_once(fresh["events"], "node 2's stream from its start")
        if not ran.exists() or ran.read_text() != "once\n":
            raise Fail(f"the confirmed command's output: {ran.read_text() if ran.exists() else 'none'!r}")
        print(f"ok: a follower at node 1 and node 2 in turn had the run's session started and ended on node 1, its "
              f"confirmation held there and its states, each once ({len(seqs)} events, none twice, none missed); "
              "node 2's stream alone has each once")

        # 2. A session on each node, node 1's call held; node 1 restarts.
        mcp_call(n2, "box", "true")
        held = mcp_call(n1, "held", f"echo x >> {w / 'x'}")
        if (held.get("structuredContent") or {}).get("code") != "approval_required":
            raise Fail(f"the call on held wasn't held: {json.dumps(held)[:600]}")
        f.until([n1, n2], 30, "both agent sessions and the held call, in the stream",
                lambda ev: once(ev, type="session.started", target="box", kind="agent")
                and once(ev, type="session.started", target="held", kind="agent")
                and once(ev, type="confirmation.pending", target="held", run=None))
        box = once(f.events, type="session.started", target="box", kind="agent")[0]["session"]
        on1 = once(f.events, type="session.started", target="held", kind="agent")[0]["session"]
        n1.kill(signal.SIGTERM)
        n1.start()
        n1.ready()
        doc = f.read(n2)
        open_now = [s["session"] for s in doc.get("sessions") or []]
        if not doc["missed"] or box not in open_now or on1 in open_now:
            raise Fail(f"node 2's stream after node 1's restart, from before it (after {f.after}): missed "
                       f"{doc['missed']}, sessions {open_now} (node 2's {box}, node 1's {on1})")
        if any(e["seq"] <= f.after for e in doc["events"]):
            raise Fail(f"after node 1's restart, events from before it: {json.dumps(doc['events'])[:800]}")
        f.take(doc)
        doc = f.follow(n1, 0)
        if doc["sessions"] is not None:
            raise Fail(f"node 1's stream from the answer's after has sessions: {json.dumps(doc)[:600]}")
        print("ok: node 1 restarted: the follower's after from before it is missed at node 2, with node 2's session "
              "open and node 1's not; from the answer's after, node 1 misses nothing")
        status = 0
    except Fail as e:
        print(f"FAIL: {e}")
        for node in started:
            print(f"--- node {node.i}'s log, its end:\n{node.tail()}")
    finally:
        # agent-run --stop exits 1 when part of the stop failed: that fails the check too.
        if run_json and run_json.exists():
            stop = subprocess.run([sys.executable, "-I", str(AGENT_RUN), "--stop", str(run_json), "--rm"],
                                  capture_output=True, text=True, timeout=120)
            if stop.returncode != 0:
                print(f"FAIL: agent-run --stop exited {stop.returncode}: {(stop.stderr or stop.stdout)[-800:]}")
                failed_stop = True
        for node in started:
            node.kill(signal.SIGTERM)
        for p in procs:
            if p.poll() is None:
                os.killpg(p.pid, signal.SIGTERM)
                p.wait()
        shutil.rmtree(w, ignore_errors=True)
    return 1 if failed_stop else status


if __name__ == "__main__":
    sys.exit(main())
