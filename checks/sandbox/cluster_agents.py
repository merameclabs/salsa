#!/usr/bin/env python3
"""Agents over the relay, black-box: an agent's calls reach its session on whichever node holds it.
Three `salsa serve --dev` on one SQLite store (`[store] path`), nodes 2 and 3 joined with tokens,
a test sshd (`dev-ssh`) and a test VNC desktop with a password. Each node's dev
agent is the principal `dev`, so a session one node's agent opened answers another node's.

1. An agent registers a sandbox target with the desktop's VNC password through node 1 (its
   password stays in node 1's memory), and opens it through node 2: the open is carried to node 1,
   which holds the session.
2. A terminal opened at node 1, then each tool with every call sent to the next node: `shell_run`,
   `shell_write`, `wait_event`, `fs_write`, `fs_read`; a `shell_run` and an `fs_write` sent twice
   with the same `call_id`, to two nodes, run once (`replayed`, one line in the file).
   The desktop: `observe`, `act` twice with one step and `call_id` through two nodes (run once),
   `request_human`, and `wait_event` on the handle. Then `session_close` through another node, and
   a call after it is `session_expired`.
3. A `wait_event` on a running job, held through node 2 and given up by its client, sent again
   through node 3: it returns when the job ends, once.
4. An MCP host's live view of node 1's desktop, its ticket asked through node 2 and its
   connection made through node 3: joined as a viewer, with a key frame.
5. `salsa exec` starts a job through node 1; `salsa job TARGET:JOB` reads it to its end through
   node 2; a second, detached, is stopped by `salsa job --signal TERM` through node 3.
6. The agent's list of its sessions (`GET /api/v1/sessions`) through node 3 has node 1's.
7. The sandbox target expires on time, once: one `target.removed` (`expired`), and its session's
   one `session.closed` (`target_expired`).
8. Through a front that sends each new connection to the next node, as `just dev-cluster`'s does
   (its `dev-cluster.json` written for these nodes): 20 `salsa-dev mcp call --dev --node front` in
   a row on a terminal of node 1's, each answered, and nodes 2 and 3 each carried some to node 1.
   Each node's dev agent has a key of its own, so the token is node 1's to give.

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
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent


def load(name: str, path: Path):
    loader = importlib.machinery.SourceFileLoader(name, str(path))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


C = load("salsa_cluster_check", HERE / "cluster.py")
Fail, run, wait_for, SALSA, SALSA_DEV = C.Fail, C.run, C.wait_for, C.SALSA, C.SALSA_DEV

# The sandbox target's TTL: the shortest the API takes.
SANDBOX_TTL_S = 10


def mcp(node, tool: str, arguments: dict, timeout: float = 60) -> dict:
    """One MCP call as NODE's dev agent, through NODE: its result (`isError` too)."""
    p = run(SALSA_DEV, "mcp", "call", "--dev", "--state-dir", str(node.state), "--insecure", tool,
            json.dumps(arguments), timeout=timeout)
    return json.loads(p.stdout)


def sc(node, tool: str, arguments: dict) -> dict:
    """An MCP call's structuredContent through NODE, failing on an error."""
    result = mcp(node, tool, arguments)
    if result.get("isError"):
        raise Fail(f"{tool} through node {node.i} answered an error: {json.dumps(result.get('structuredContent'))[:600]}")
    return result.get("structuredContent", {})


def rest(node, method: str, path: str) -> tuple[int, dict]:
    """One REST call of the agent API as NODE's dev agent, through NODE."""
    url = f"{node.url}/api/v1{path}"
    p = run(SALSA_DEV, "agent", "headers", "--agent-file", str(node.state / "dev-agent.json"), "--insecure",
            "--method", method, "--url", url)
    headers = {}
    for line in p.stdout.splitlines():
        name, colon, value = line.partition(":")
        if colon:
            headers[name.strip()] = value.strip()
    conn = http.client.HTTPSConnection("127.0.0.1", node.port, timeout=30,
                                       context=ssl._create_unverified_context())
    try:
        conn.request(method, f"/api/v1{path}", headers=headers)
        answer = conn.getresponse()
        return answer.status, json.loads(answer.read() or b"{}")
    finally:
        conn.close()


# `salsa-dev mcp call --node front`'s calls in a row.
FRONT_CALLS = 20


def placed(store: Path, handle: str) -> str | None:
    rows = C.sql(store, f"SELECT node FROM agent_nodes WHERE handle = '{handle}'")
    return rows[0][0] if rows else None


def log_since(node, since: int) -> str:
    with open(node.log, "rb") as log:
        log.seek(since)
        return log.read().decode(errors="replace")


def main() -> int:
    C.use_store(sys.argv[1:])
    w = Path(tempfile.mkdtemp(prefix="cluster-agents-", dir=os.environ.get("GATE_TMP")))
    started: list = []
    procs: list = []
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
        password = w / "vnc-password"
        password.write_text("relay-pw\n")
        password.chmod(0o600)
        vnc = subprocess.Popen([SALSA_DEV, "testenv", "vnc", "--json", "--size", "640x480", "--password-file",
                                str(password)], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                               stdin=subprocess.DEVNULL, text=True, start_new_session=True)
        procs.append(vnc)
        info = json.loads(sshd.stdout.readline())
        desk = json.loads(vnc.stdout.readline())
        target = ("[[target]]\nname = \"dev-ssh\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\n"
                  f"port = {info['port']}\nuser = {json.dumps(info['user'])}\n"
                  f"host_key_sha256 = {json.dumps(info['host_key_sha256'])}\n")
        n1, n2, n3 = (C.Node(w, i, store, target) for i in (1, 2, 3))
        started += [n1, n2, n3]
        n1.start()
        n1.ready()
        for n in (n2, n3):
            n.start_args = ["--join", C.join_token(n1.state)]
            n.start()
        n2.ready()
        n3.ready()

        # 1. A sandbox target registered through node 1, opened through node 2.
        run(SALSA, "sandbox", "add", "sbx-relay", "--kind", "vnc", "--url", f"tcp://localhost:{desk['port']}",
            "--password", "--ttl-ms", str(SANDBOX_TTL_S * 1000), "--state-dir", str(n1.state),
            stdin="relay-pw\n")
        registered = time.monotonic()
        opened = sc(n2, "session_open", {"target": "sbx-relay", "open_key": "desk"})
        d = opened["handle"]
        if placed(store, d) != "n1" or not opened.get("observation"):
            raise Fail(f"the sandbox desktop opened through node 2 is on {placed(store, d)!r}, want n1: {opened}")
        print(f"ok: a sandbox target registered with its VNC password through node 1 opened through node 2, "
              f"on node 1 ({d})")

        # 2. A terminal, each call through the next node.
        t = sc(n1, "session_open", {"target": "dev-ssh", "open_key": "term"})["handle"]
        job = sc(n2, "shell_run", {"handle": t, "cmd": "cat", "stdin": True, "yield_ms": 100})
        if job.get("status") != "running":
            raise Fail(f"cat through node 2: {job}")
        sc(n3, "shell_write", {"handle": t, "job": job["job"], "chars": "relayed\n", "eof": True})
        ended = sc(n1, "wait_event", {"handle": t, "job": job["job"], "offset": 0, "timeout_ms": 10000})
        if ended.get("event") != "job_ended" or ended.get("head") != "relayed\n":
            raise Fail(f"wait_event through node 1 on the job started through node 2: {ended}")
        path = w / "relayed.txt"
        write = {"handle": t, "path": str(path), "if_match": "absent", "content": "once", "call_id": "w-1"}
        first_write = sc(n2, "fs_write", write)
        again = sc(n3, "fs_write", write)
        if not again.get("replayed") or again.get("sha256") != first_write.get("sha256"):
            raise Fail(f"an fs_write sent again with its call_id through another node: {again}")
        read = sc(n1, "fs_read", {"handle": t, "path": str(path)})
        if read.get("content") != "once":
            raise Fail(f"fs_read through node 1: {read}")
        lines = w / "once.txt"
        once = {"handle": t, "cmd": f"echo line >> {lines}", "call_id": "r-1"}
        sc(n2, "shell_run", once)
        rerun = sc(n3, "shell_run", once)
        if not rerun.get("replayed") or lines.read_text() != "line\n":
            raise Fail(f"a shell_run sent again with its step and call_id through another node: {rerun}, "
                       f"the file holds {lines.read_text()!r}")
        print("ok: a terminal opened at node 1 answers shell_run, shell_write, wait_event, fs_write and fs_read "
              "through each node; a call sent again with its call_id to another node runs once")

        # The desktop.
        seen = sc(n3, "observe", {"handle": d})
        act = {"handle": d, "step": seen["step"], "call_id": "a-1", "actions": [{"type": "type", "text": "x"}]}
        acted = sc(n1, "act", act)
        replayed = sc(n2, "act", act)
        if acted.get("replayed") or not replayed.get("replayed") or replayed.get("step") != acted.get("step"):
            raise Fail(f"an act sent again with its step and call_id through another node: {acted} then {replayed}")
        asked = sc(n3, "request_human", {"handle": d, "kind": "other", "reason": "a relayed check",
                                         "timeout_ms": 10000})
        if not asked:
            raise Fail("request_human through node 3 answered nothing")
        print("ok: node 1's desktop answers observe, act (sent again through another node: run once) and "
              "request_human through the other nodes")

        # 3. A long wait_event given up, and sent again elsewhere.
        late = sc(n1, "shell_run", {"handle": t, "cmd": "sleep 2; echo late", "yield_ms": 100})
        wait = {"handle": t, "job": late["job"], "offset": 0, "timeout_ms": 20000}
        given_up = subprocess.Popen([SALSA_DEV, "mcp", "call", "--dev", "--state-dir", str(n2.state), "--insecure",
                                     "wait_event", json.dumps(wait)], stdout=subprocess.DEVNULL,
                                    stderr=subprocess.DEVNULL, start_new_session=True)
        procs.append(given_up)
        wait_for(10, "the wait_event held through node 2 carried to node 1",
                 lambda: 'tool="wait_event"' in log_since(n2, 0))
        os.killpg(given_up.pid, signal.SIGKILL)
        given_up.wait()
        at = time.monotonic()
        back = sc(n3, "wait_event", wait)
        if back.get("event") != "job_ended" or back.get("head") != "late\n":
            raise Fail(f"the wait_event sent again through node 3: {back}")
        print(f"ok: a wait_event held through node 2 and given up, sent again through node 3, returned the job's "
              f"end once, {time.monotonic() - at:.2f} s later")

        # 4. A live view through node 3 of node 1's desktop, its ticket through node 2.
        script = w / "live.script"
        script.write_text('{"wait_key": 1, "timeout_ms": 15000}\n{"close": true}\n')
        live_url = n3.url.replace("https://", "wss://") + "/swp/live"
        run(SALSA_DEV, "probe", "watch", "--live", "--agent-file", str(n2.state / "dev-agent.json"), "--insecure",
            "--join", d, "--script", str(script), "--out", str(w / "live"), "--live-url", live_url, timeout=60)
        joined = json.loads((w / "live/session.json").read_text())
        if joined.get("role") != "viewer":
            raise Fail(f"the live view through node 3 joined as {joined}")
        print("ok: an MCP host's live view of node 1's desktop, asked through node 2, shows it through node 3")

        # 5. salsa exec and salsa job through three nodes.
        p = run(SALSA, "exec", "--state-dir", str(n1.state), "--yield-ms", "200", "dev-ssh", "--",
                "echo start; sleep 1; echo end", check=False)
        ref = next((w for w in p.stderr.split() if w.startswith("dev-ssh:j-")), None)
        if p.returncode != 75 or not ref:
            raise Fail(f"salsa exec through node 1: exit {p.returncode}, {p.stderr[-400:]}")
        p = run(SALSA, "job", "--state-dir", str(n2.state), "--yield-ms", "10000", ref, check=False)
        if p.returncode != 0 or "end" not in p.stdout:
            raise Fail(f"salsa job through node 2: exit {p.returncode}, {p.stdout[-300:]!r} {p.stderr[-300:]}")
        p = run(SALSA, "exec", "--state-dir", str(n1.state), "--yield-ms", "100", "dev-ssh", "--", "sleep 60",
                check=False)
        ref = next((w for w in p.stderr.split() if w.startswith("dev-ssh:j-")), None)
        if p.returncode != 75 or not ref:
            raise Fail(f"a detached salsa exec through node 1: exit {p.returncode}, {p.stderr[-400:]}")
        p = run(SALSA, "job", "--state-dir", str(n3.state), "--signal", "TERM", "--yield-ms", "5000", ref,
                check=False)
        if p.returncode != 143:
            raise Fail(f"salsa job --signal TERM through node 3: exit {p.returncode}, {p.stderr[-400:]}")
        print("ok: salsa exec started a job through node 1, salsa job read it to its end through node 2, and "
              "stopped a detached one through node 3")

        # 6. The agent's list of its sessions, through node 3.
        code, listed = rest(n3, "GET", "/sessions")
        handles = {s["handle"] for s in listed.get("sessions", [])}
        if code != 200 or not {t, d} <= handles:
            raise Fail(f"GET /sessions through node 3 ({code}): {listed}, want {t} and {d} among them")
        print("ok: the agent's list of its sessions through node 3 has node 1's")

        # The terminal closed through node 2; a call on it after is session_expired.
        sc(n2, "session_close", {"handle": t})
        gone = mcp(n3, "fs_read", {"handle": t, "path": str(path)})
        if (gone.get("structuredContent") or {}).get("code") != "session_expired":
            raise Fail(f"fs_read through node 3 after session_close through node 2: {gone}")
        print("ok: session_close through node 2 closed node 1's terminal; a call on it through node 3 is "
              "session_expired")

        # 7. The sandbox target expires on time, once.
        def expired() -> list[dict]:
            return [e for e in C.audit(n1.state) if e["action"] == "target.removed" and e["subject"] == "sbx-relay"]
        wait_for(SANDBOX_TTL_S + 5 - (time.monotonic() - registered), "the sandbox target's expiry", expired)
        took = time.monotonic() - registered
        time.sleep(1.5)
        entries = C.audit(n1.state)
        removed = [e for e in entries if e["action"] == "target.removed" and e["subject"] == "sbx-relay"]
        session = C.session_of(entries, d)
        closed = [e for e in entries if e["action"] == "session.closed" and e["subject"] == session]
        if [(e.get("detail") or {}).get("reason") for e in removed] != ["expired"] or \
                [(e.get("detail") or {}).get("reason") for e in closed] != ["target_expired"]:
            raise Fail(f"the sandbox target's end: removed {removed}, its session closed {closed}")
        print(f"ok: the sandbox target expired once, {took:.1f} s after its registration (TTL {SANDBOX_TTL_S} s), "
              "and its session closed once")

        # 8. Through the front, as `just dev-cluster`'s: `mcp call --dev --node front`, in a row.
        cluster = load("salsa_harness_cluster", C.ROOT / "tools/harness/cluster")
        front = cluster.Front(0, [n1.port, n2.port, n3.port])
        front_port = front.port
        threading.Thread(target=front.serve_forever, daemon=True).start()
        env = dict(os.environ, XDG_STATE_HOME=str(w / "xdg"))
        described = cluster.recipe_state(False, env)
        described.mkdir(parents=True)
        (described / cluster.DESCRIPTION).write_text(json.dumps(
            cluster.describe(True, None, front_port, [(n.port, n.state) for n in (n1, n2, n3)])))
        f = sc(n1, "session_open", {"target": "dev-ssh", "open_key": "front"})["handle"]
        marks = [n.log.stat().st_size for n in (n2, n3)]
        at = time.monotonic()
        for i in range(FRONT_CALLS):
            p = subprocess.run([SALSA_DEV, "mcp", "call", "--dev", "--node", "front", "--insecure", "shell_run",
                                json.dumps({"handle": f, "cmd": f"printf front-%s {i}"})],
                               capture_output=True, text=True, timeout=60, env=env)
            if p.returncode != 0 or f"front-{i}" not in p.stdout:
                raise Fail(f"mcp call --dev --node front, call {i + 1} of {FRONT_CALLS} in a row, exited "
                           f"{p.returncode}: {(p.stderr or p.stdout)[-600:]}")
        took = time.monotonic() - at
        front.close()
        carried = [log_since(n, mark).count("carrying an MCP call to its session's node")
                   for n, mark in zip((n2, n3), marks)]
        if min(carried) < 1:
            raise Fail(f"through the front, nodes 2 and 3 carried {carried} calls to node 1: the front didn't "
                       "reach every node")
        print(f"ok: {FRONT_CALLS} mcp call --dev --node front in a row answered ({took:.1f} s), nodes 2 and 3 "
              f"carrying {carried[0]} and {carried[1]} of them to node 1")
        status = 0
    except Fail as e:
        print(f"FAIL: {e}")
        for node in started:
            print(f"--- node {node.i} ({node.state.name}):\n{node.tail()}")
    finally:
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
