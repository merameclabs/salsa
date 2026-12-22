#!/usr/bin/env python3
"""Placement, black-box: a full node hands a new desktop to the node with the most room, and
an agent's limits hold for the cluster. Three `salsa serve --dev` on one SQLite store (`[store]
path`), nodes 2 and 3 joined with tokens, each with `[budget] desktops = 2` and
`[limits] sessions = 2, calls_per_minute = 12`; a test sshd (`dev-ssh`) and a test VNC desktop
(`desk`, x11vnc `-shared`).

1. Six desktops opened through node 1's URL alone (`salsa-dev probe desktop`, one after another):
   two on node 1 and two on each of the others (the store's `session_nodes`: each time the node
   with the most room), each with frames; `salsa node list` shows each node with no desktop left.
   The seventh is refused `at_capacity`, saying every node is full. One of node 2's ended (an
   admin's end, through node 1), the next opens, on node 2.
   At the same moment (they all read the same rows, which name the same node):
   with one place on node 2 and two on node 3, three desktops started together through node 1 all
   open, one on node 2 and two on node 3; with one place on each, two of the dev agent's
   `session_open` on the desktop sent together through node 1 both open, one on each.
   A node gone silent and not yet gone: node 3 (two places) stopped (SIGSTOP to each of its
   processes, as its machine standing still), node 2 with one, a
   desktop through node 1 opens on node 2 after node 3's link times out, and node 3 goes on.
2. Node 3 with one place (a desktop through node 1 took the other): an agent run started through
   node 1 (tools/harness/agent-run, a fake provider) on the desktop is driven by node 3, opens its
   desktop there, takes a screenshot and ends `done`.
3. The dev agent (each node's is `dev`): a terminal through node 1 and one through node 2, each
   with an `open_key` of its own; its third, through node 3, and a fourth through node 1, are
   refused `rate_limited` (`sessions`). Then 24 calls, eight through each node at once: with 12
   a minute, every call the agent made through any node in the check comes to at most 12 and
   what the bucket refilled meanwhile (1 every 5 s), not 12 a node, and each node refused some.
4. Node 3 stopped (SIGTERM): `gone`, its row still saying it has room. Nodes 1 and 2 full, a
   desktop through node 1 is refused `at_capacity`: a gone node is given nothing.

Every wait has a deadline. It prints `ok: …` lines, or `FAIL: …` and exits 1.
"""

from __future__ import annotations

import concurrent.futures
import importlib.machinery
import importlib.util
import json
import os
import shutil
import signal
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
A = C.agent_run_module()

DESKTOPS = 2
SESSIONS = 2
CALLS_PER_MINUTE = 12
LIMITS = (f"\n[budget]\ndesktops = {DESKTOPS}\n\n[limits]\nsessions = {SESSIONS}\n"
          f"calls_per_minute = {CALLS_PER_MINUTE}\n")


class Desktop:
    """A person's desktop on `desk`, opened through NODE's URL and held: `salsa-dev probe desktop`."""

    def __init__(self, w: Path, name: str, node, hold_ms: int = 300_000):
        self.name, self.session_file = name, w / f"{name}.session"
        self.out, self.err = w / f"{name}.json", w / f"{name}.err"
        with open(self.out, "wb") as out, open(self.err, "wb") as err:
            self.proc = subprocess.Popen(
                [SALSA_DEV, "probe", "desktop", "--url", f"wss://127.0.0.1:{node.port}/swp", "--insecure",
                 "--target", "desk", "--hold-ms", str(hold_ms), "--session-file", str(self.session_file)],
                stdout=out, stderr=err, stdin=subprocess.DEVNULL, start_new_session=True)
        self.session = ""

    def opened(self) -> str:
        """Its session's id, once it is usable: open, and its first frame came (the probe's
        session file). A desktop ended later had frames, however soon."""
        def up():
            if self.session_file.exists() and self.session_file.read_text().strip():
                return True
            if self.proc.poll() is not None:
                raise Fail(f"desktop {self.name} ended before it opened: {self.err.read_text()[-600:]} "
                           f"{self.out.read_text()[-600:]}")
            return False
        wait_for(30, f"desktop {self.name} opened", up)
        self.session = json.loads(self.session_file.read_text())["session_id"]
        return self.session

    def ended(self) -> dict:
        """Its summary, once its session has ended: frames came."""
        try:
            self.proc.wait(timeout=30)
        except subprocess.TimeoutExpired:
            raise Fail(f"desktop {self.name}'s probe didn't end after its session did")
        text = self.out.read_text()
        try:
            summary = json.loads(text)
        except ValueError:
            raise Fail(f"desktop {self.name}'s probe printed no summary: {text[-400:]} {self.err.read_text()[-400:]}")
        if not summary.get("frames"):
            raise Fail(f"desktop {self.name} had no frames: {text[-600:]}")
        return summary

    def stop(self) -> None:
        if self.proc.poll() is None:
            os.killpg(self.proc.pid, signal.SIGTERM)
            self.proc.wait()


def refused_desktop(w: Path, name: str, node) -> None:
    """A desktop through NODE that must be refused `at_capacity`."""
    p = run(SALSA_DEV, "probe", "desktop", "--url", f"wss://127.0.0.1:{node.port}/swp", "--insecure",
            "--target", "desk", "--expect-error", "at_capacity", check=False, timeout=60)
    if p.returncode != 0:
        raise Fail(f"desktop {name} through node {node.i} wasn't refused at_capacity: {p.stdout[-600:]} {p.stderr[-600:]}")


def node_of(store: Path, session: str) -> str:
    """The node the store places SESSION on (written as the session opens, after its first answer)."""
    rows: list = []

    def placed() -> bool:
        rows[:] = C.sql(store, f"SELECT node FROM session_nodes WHERE session = '{session}'")
        return bool(rows)
    wait_for(5, f"the store placing {session}", placed)
    return rows[0][0]


def end(node, session: str) -> None:
    """An admin's end of SESSION, asked through NODE (the dev user is an admin)."""
    status, doc = A.api(node.url, "POST", f"/admin/live-sessions/{session}/end")
    if status not in (200, 204):
        raise Fail(f"ending {session} through node {node.i}: {status} {doc}")


def agent_node(store: Path, handle: str) -> str:
    rows = C.sql(store, f"SELECT node FROM agent_nodes WHERE handle = '{handle}'")
    if not rows:
        raise Fail(f"the store places no agent session {handle}")
    return rows[0][0]


def room(node) -> dict[str, int]:
    return {name: n["room"]["desktops"] for name, n in C.nodes(node.state).items() if n["state"] == "serving"}


# Each MCP call the dev agent made: (when it was sent, when it was answered, through which node,
# admitted).
CALLS: list[tuple[float, float, int, bool]] = []


def mcp(node, tool: str, arguments: dict, open_key: str | None = None) -> dict:
    """One MCP call as NODE's dev agent through NODE (and with OPEN_KEY, its session_open on dev-ssh
    first, two calls): its result, each call recorded."""
    args = [SALSA_DEV, "mcp", "call", "--dev", "--state-dir", str(node.state), "--insecure"]
    if open_key:
        args += ["--open", "dev-ssh", "--open-key", open_key]
    at = time.monotonic()
    p = run(*args, tool, json.dumps(arguments), check=False, timeout=90)
    try:
        result = json.loads(p.stdout)
    except ValueError:
        raise Fail(f"{tool} through node {node.i}: exit {p.returncode}: {p.stderr[-600:]}")
    sc = result.get("structuredContent") or {}
    # Refused by its calls' bucket, not by another limit (a session's is rate_limited too).
    admitted = not (sc.get("code") == "rate_limited" and "calls a minute" in sc.get("message", ""))
    answered = time.monotonic()
    if open_key and any(line.startswith("session_open") for line in p.stderr.splitlines()):
        # The open answered a session (an admitted call), and the tool was called with it.
        CALLS.append((at, answered, node.i, True))
    CALLS.append((at, answered, node.i, admitted))
    return result


def main() -> int:
    C.use_store(sys.argv[1:])
    w = Path(tempfile.mkdtemp(prefix="cluster-placement-", dir=os.environ.get("GATE_TMP")))
    started: list = []
    procs: list = []
    desktops: list[Desktop] = []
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
        vnc = subprocess.Popen([SALSA_DEV, "testenv", "vnc", "--json", "--size", "640x480"],
                               stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL,
                               text=True, start_new_session=True)
        procs.append(vnc)
        info = json.loads(sshd.stdout.readline())
        desk = json.loads(vnc.stdout.readline())
        target = ("[[target]]\nname = \"dev-ssh\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\n"
                  f"port = {info['port']}\nuser = {json.dumps(info['user'])}\n"
                  f"host_key_sha256 = {json.dumps(info['host_key_sha256'])}\n\n"
                  f"[[target]]\nname = \"desk\"\nkind = \"vnc\"\nhost = \"127.0.0.1\"\nport = {desk['port']}\n")
        n1, n2, n3 = (C.Node(w, i, store, target, LIMITS) for i in (1, 2, 3))
        started += [n1, n2, n3]
        n1.start()
        n1.ready()
        for n in (n2, n3):
            n.start_args = ["--join", C.join_token(n1.state)]
            n.start()
            n.ready()
        wait_for(10, "three nodes up, each with 2 desktops of room",
                 lambda: room(n1) == {"n1": DESKTOPS, "n2": DESKTOPS, "n3": DESKTOPS})

        # --- 1. Six desktops through node 1 ------------------------------------------------------
        where: dict[str, str] = {}
        for i in range(6):
            d = Desktop(w, f"d{i + 1}", n1)
            desktops.append(d)
            sid = d.opened()
            where[sid] = node_of(store, sid)
        placed = sorted(where.values())
        if placed != ["n1", "n1", "n2", "n2", "n3", "n3"]:
            raise Fail(f"six desktops through node 1 went to {[where[d.session] for d in desktops]}")
        if [where[d.session] for d in desktops[:2]] != ["n1", "n1"]:
            raise Fail(f"node 1's own room wasn't used first: {[where[d.session] for d in desktops]}")
        wait_for(5, "salsa node list: no desktop left on any node", lambda: room(n1) == {"n1": 0, "n2": 0, "n3": 0})
        print(f"ok: six desktops through node 1's URL: {[where[d.session] for d in desktops]}, "
              "and salsa node list shows no room left on any")
        refused_desktop(w, "d7", n1)
        print("ok: the seventh desktop is refused at_capacity")
        on_n2 = next(d for d in desktops if where[d.session] == "n2")
        end(n1, on_n2.session)
        on_n2.ended()
        wait_for(5, "node 2's room back", lambda: room(n1).get("n2") == 1)
        d8 = Desktop(w, "d8", n1)
        desktops.append(d8)
        sid = d8.opened()
        where[sid] = node_of(store, sid)
        if where[d8.session] != "n2":
            raise Fail(f"with room on node 2 alone, the next desktop went to {where[d8.session]}")
        print("ok: one of node 2's ended through node 1; the next desktop through node 1 opened on node 2")

        def end_on(node_name: str, count: int) -> None:
            for d in [d for d in desktops if d.proc.poll() is None and where.get(d.session) == node_name][:count]:
                end(n1, d.session)
                d.ended()

        # --- 1b. At the same moment -----------------------------------------------------------------
        end_on("n2", 1)
        end_on("n3", 2)
        wait_for(5, "one place on node 2, two on node 3", lambda: room(n1) == {"n1": 0, "n2": 1, "n3": 2})
        together = [Desktop(w, f"t{i + 1}", n1) for i in range(3)]
        desktops += together
        for d in together:
            sid = d.opened()
            where[sid] = node_of(store, sid)
        if sorted(where[d.session] for d in together) != ["n2", "n3", "n3"]:
            raise Fail(f"three desktops at once through node 1 went to {[where[d.session] for d in together]}")
        wait_for(5, "no desktop left on any node", lambda: room(n1) == {"n1": 0, "n2": 0, "n3": 0})
        print(f"ok: three desktops at once through full node 1 all opened: {[where[d.session] for d in together]}")
        end_on("n2", 1)
        end_on("n3", 1)
        wait_for(5, "one place on nodes 2 and 3", lambda: room(n1) == {"n1": 0, "n2": 1, "n3": 1})
        with concurrent.futures.ThreadPoolExecutor(2) as pool:
            opens = list(pool.map(lambda k: mcp(n1, "session_open", {"target": "desk", "open_key": k}),
                                  ["p1", "p2"]))
        handles = []
        for r in opens:
            sc = r.get("structuredContent") or {}
            if r.get("isError") or not sc.get("handle"):
                raise Fail(f"two of the agent's desktops at once through full node 1: {json.dumps(opens)[:900]}")
            handles.append(sc["handle"])
        agents_on = sorted(agent_node(store, h) for h in handles)
        if agents_on != ["n2", "n3"]:
            raise Fail(f"two of the agent's desktops at once through node 1 went to {agents_on}")
        print("ok: two of the agent's desktops at once through full node 1 both opened, on nodes 2 and 3")
        for h in handles:
            r = mcp(n1, "session_close", {"handle": h})
            if r.get("isError"):
                raise Fail(f"closing the agent's {h} through node 1: {json.dumps(r)[:600]}")
        wait_for(10, "the agent's desktops closed", lambda: room(n1) == {"n1": 0, "n2": 1, "n3": 1}
                 and not C.sql(store, "SELECT handle FROM agent_nodes"))

        # --- 1c. A node gone silent, not yet gone ---------------------------------------------------
        end_on("n3", 1)
        wait_for(5, "one place on node 2, two on node 3", lambda: room(n1) == {"n1": 0, "n2": 1, "n3": 2})
        C.signal_node(n3, signal.SIGSTOP)
        try:
            silent = Desktop(w, "s1", n1)
            desktops.append(silent)
            sid = silent.opened()
            where[sid] = node_of(store, sid)
        finally:
            C.signal_node(n3, signal.SIGCONT)
        if where[sid] != "n2":
            raise Fail(f"with node 3 stopped, a desktop through node 1 went to {where[sid]}")
        wait_for(10, "node 3 back, with its two places", lambda: room(n1) == {"n1": 0, "n2": 0, "n3": 2})
        print("ok: node 3 stopped and not yet gone, a desktop through node 1 opened on node 2")

        # --- 2. An agent run on a full node -------------------------------------------------------
        # Node 3 with one place: the place it holds for the run's start doesn't keep the run's
        # desktop out.
        r1 = Desktop(w, "r1", n1)
        desktops.append(r1)
        sid = r1.opened()
        where[sid] = node_of(store, sid)
        if where[sid] != "n3":
            raise Fail(f"with room on node 3 alone, a desktop through node 1 went to {where[sid]}")
        wait_for(5, "one place on node 3", lambda: room(n1) == {"n1": 0, "n2": 0, "n3": 1})
        p = run(sys.executable, "-I", str(C.AGENT_RUN), "desk", "look at the desktop", "--url", n1.url, "--",
                "screenshot", "say", "Looked at it.", "done", timeout=120)
        out = json.loads(p.stdout)
        procs_runs = [out]
        try:
            run_id = out["run"]

            def state_now() -> str | None:
                status_, doc = A.api(n1.url, "GET", "/runs")
                return next((r["state"] for r in doc.get("items", []) if r["id"] == run_id), None)
            wait_for(60, "the run's end", lambda: state_now() in ("done", "failed", "stopped"))
            state = state_now()
            doc = A.api(n1.url, "GET", f"/runs/{run_id}/events")[1]
            driver = C.sql(store, f"SELECT node FROM run_heads WHERE run = '{run_id}' AND node IS NOT NULL")
            opened_on = [e for e in C.audit(n1.state) if e["action"] == "session.opened"
                         and e["actor"].startswith(f"{run_id}/")]
            if state != "done" or not driver or driver[0][0] != "n3":
                said = [(e["kind"], e.get("text", "")[:200]) for e in doc.get("events", [])]
                raise Fail(f"the run started at full node 1: {state}, driven by {driver}: {said}")
            if not opened_on:
                raise Fail(f"the run opened no session: {json.dumps(doc)[:800]}")
            print(f"ok: a run started through full node 1 is driven by node 3, opened its desktop there and ended {state}")
        finally:
            for o in procs_runs:
                run(sys.executable, "-I", str(C.AGENT_RUN), "--stop", json.dumps(o), "--rm", check=False, timeout=60)

        # --- 3. An agent's limits across the nodes ------------------------------------------------
        for node, key in ((n1, "a"), (n2, "b")):
            r = mcp(node, "shell_run", {"cmd": "true"}, open_key=key)
            if r.get("isError"):
                raise Fail(f"the agent's session {key} through node {node.i}: {json.dumps(r)[:600]}")
        for node, key in ((n3, "c"), (n1, "d")):
            r = mcp(node, "shell_run", {"cmd": "true"}, open_key=key)
            sc = r.get("structuredContent") or {}
            if not r.get("isError") or sc.get("code") != "rate_limited" or "[limits] sessions" not in sc.get("message", ""):
                raise Fail(f"the agent's third session, through node {node.i}: {json.dumps(r)[:600]}")
        print(f"ok: the agent's sessions through nodes 1 and 2 open; a third, through node 3 or node 1, is "
              f"refused rate_limited ([limits] sessions = {SESSIONS})")
        nowhere = {"handle": "sh-000000000000000000000000", "timeout_ms": 0}
        with concurrent.futures.ThreadPoolExecutor(6) as pool:
            list(pool.map(lambda n: mcp(n, "wait_event", nowhere), [n1, n2, n3] * 8))
        # Every call taken was taken between the first's sending and the last's answer: in that
        # time one bucket holds its 12, and refills 1 every 5 s.
        admitted = sum(1 for *_, ok in CALLS if ok)
        spent = max(c[1] for c in CALLS) - min(c[0] for c in CALLS)
        most = CALLS_PER_MINUTE + int(spent * CALLS_PER_MINUTE / 60)
        refused_on = {i for _, _, i, ok in CALLS[-24:] if not ok}
        if admitted > most or admitted < CALLS_PER_MINUTE or refused_on != {1, 2, 3}:
            raise Fail(f"{admitted} of the agent's {len(CALLS)} calls admitted in {spent:.1f} s (at most {most} "
                       f"with {CALLS_PER_MINUTE} a minute for the cluster), refused through nodes {sorted(refused_on)}")
        print(f"ok: {admitted} of the agent's {len(CALLS)} calls through three nodes admitted in {spent:.1f} s "
              f"(at most {most}: {CALLS_PER_MINUTE} a minute for the cluster, not for each node)")

        # --- 4. A gone node is given nothing ------------------------------------------------------
        n3.kill(signal.SIGTERM)
        wait_for(5, "node 3 gone", lambda: C.nodes(n1.state)["n3"]["state"] == "gone")
        if room(n1) != {"n1": 0, "n2": 0}:
            raise Fail(f"nodes 1 and 2 aren't full: {room(n1)}")
        refused_desktop(w, "d9", n1)
        print(f"ok: node 3 gone (its row says {C.nodes(n1.state)['n3']['room']['desktops']} desktops of room), "
              "a desktop through node 1 is refused at_capacity")

        # Each desktop held had frames, to its end.
        for d in desktops:
            if d.proc.poll() is None and where.get(d.session) in ("n1", "n2"):
                end(n1, d.session)
                d.ended()
        print("ok: every desktop had frames")
        status = 0
    except Fail as e:
        print(f"FAIL: {e}")
        for node in started:
            print(f"--- node {node.i} ({node.state.name}):\n{node.tail()}")
    finally:
        for d in desktops:
            d.stop()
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
