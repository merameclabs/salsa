#!/usr/bin/env python3
"""A node lost, black-box: a node dies, and the others carry on without it. Three `salsa serve
--dev` on one SQLite store (`[store] path`), nodes 2 and 3 joined with a token, a test
sshd as two targets (`box`, and `held`, tagged prod: policy holds its commands), runs on the fake LLM
provider (tools/harness/agent-run), and the harness's push service as the dev person's browser
(tools/harness/push-service, a subscription of its own). Each node gives another up after 4 s of
silence (`[node] dev_lost_after_s`, --dev's stand-in for the 15 s a node waits), so that the check
waits seconds, not minutes. With `--postgres` (under `tools/pg-scratch run`) the store is a Postgres
database: cluster.py's `use_store`.

On node 2: a terminal opened there and held through node 3 (`salsa-dev bench relay`), an agent's
session, a sandbox target, a run asleep in its wait (`wait_for`, a check every 2 s until 12 s), a run
whose command is held for its person (one push note), and a run its person stopped.

1. Node 2 dies: kill -9 of every process of its `salsa serve` at once, as its machine's death
   ends them (a kill -9 of `salsa serve` alone leaves its edge to stop cleanly). The page held through node 3 hears
   `Closed { node_lost }`. Within 10 s one node (one log says it gave node 2 up) has closed each of
   node 2's sessions in the audit log, once, `node_lost`; Live lists none of them; a launch that
   resumes the terminal through node 1 is a ticket (the page is told `node_lost` on it, not "no such
   session"); its sandbox target is removed (`target.removed` `node_lost`); and its agent's handle
   answers 410 `session_expired` through node 1.
2. The runs: the sleeping one is driven by another node (`run_heads`), with one `resumed` event; it
   wakes once its wait runs out, not before, once, and its model is asked once after the wait. The
   held one is held again on its new node, one entry in the Inbox, the old confirmation gone, and
   no second push note; confirmed, its command runs once and it ends done. The stopped one stays
   stopped, with no `resumed`.
3. Node 2 started again on its state directory joins as itself: it takes back no run (their nodes
   are as they were), and closes no session a second time.

With `--pause` (on main: about a minute): node 2 stopped (SIGSTOP to each of its processes)
under a run that asks its person, for longer than the others wait, then continued. Another node
drives the run meanwhile (the person's reply through node 1, its command run once there); node 2,
continued, finds itself given up, starts its edge again (its log says so), and acts on nothing: the
command ran once, the run has one `resumed`. Then all three nodes stopped together for 10 s and
continued: no node gives another up (no `node_lost`, no line that says so in any log), as a pause of
the whole machine is no one's silence.

Every wait has a deadline. It prints `ok: …` lines, or `FAIL: …` and exits 1.
"""

from __future__ import annotations

import datetime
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
ROOT = Path(os.environ.get("REPO_ROOT") or HERE.parents[1])


def module(name: str, path: Path):
    loader = importlib.machinery.SourceFileLoader(name, str(path))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    m = importlib.util.module_from_spec(spec)
    loader.exec_module(m)
    return m


C = module("salsa_cluster_check", HERE / "cluster.py")
Fail, run, wait_for, SALSA, SALSA_DEV, AGENT_RUN = C.Fail, C.run, C.wait_for, C.SALSA, C.SALSA_DEV, C.AGENT_RUN
A = C.agent_run_module()

# How long a node waits before it gives a silent one up, here (`[node] dev_lost_after_s`).
LOST_AFTER_S = 4
GAVE_UP = b"gave up a node that stopped answering"
STARTED: list[dict] = []
HELD: list = []


def agent_run(node, target: str, task: str, *steps: str) -> dict:
    """A run on TARGET at NODE, on a fake provider of its own, with the transcript STEPS."""
    p = run(sys.executable, "-I", str(AGENT_RUN), target, task, "--url", node.url, "--", *steps, timeout=120)
    out = json.loads(p.stdout)
    STARTED.append(out)
    return out


def stop_started() -> list[str]:
    """agent-run --stop --rm of each run started: what failed."""
    failed = []
    while STARTED:
        out = STARTED.pop()
        p = subprocess.run([sys.executable, "-I", str(AGENT_RUN), "--stop", json.dumps(out), "--rm"],
                           capture_output=True, text=True, timeout=120)
        if p.returncode != 0:
            failed.append((p.stderr or p.stdout)[-400:])
    return failed


def runs(node) -> list[dict]:
    status, doc = A.api(node.url, "GET", "/runs")
    if status != 200:
        raise Fail(f"node {node.i}'s run_list: {status} {doc}")
    return doc["items"]


def run_doc(node, run_id: str) -> dict:
    return next((r for r in runs(node) if r["id"] == run_id), {})


def kinds(node, run_id: str) -> list[str]:
    status, doc = A.api(node.url, "GET", f"/runs/{run_id}/events")
    if status != 200:
        raise Fail(f"node {node.i}'s run_events of {run_id}: {status} {doc}")
    return [e["kind"] for e in doc["events"]]


def events(node, run_id: str) -> list[dict]:
    status, doc = A.api(node.url, "GET", f"/runs/{run_id}/events")
    return doc.get("events", []) if status == 200 else []


def driver(store: Path, run_id: str) -> str | None:
    rows = C.sql(store, f"SELECT node FROM run_heads WHERE run = '{run_id}' AND node IS NOT NULL")
    return rows[0][0] if rows else None


def vendor_requests(out: dict) -> list[dict]:
    log = Path(out["log"])
    return [json.loads(l) for l in log.read_text().splitlines() if l.strip()] if log.exists() else []


def when(rfc3339: str) -> datetime.datetime:
    return datetime.datetime.fromisoformat(rfc3339.replace("Z", "+00:00"))


def gave_up(nodes) -> list[int]:
    """The nodes whose logs say they gave a node up, since their start."""
    out = []
    for n in nodes:
        with open(n.log, "rb") as log:
            log.seek(n.since)
            out += [n.i] * log.read().count(GAVE_UP)
    return out


signal_node = C.signal_node


def die(node) -> None:
    """NODE's machine dies."""
    signal_node(node, signal.SIGKILL)
    node.proc.wait(timeout=20)


def rest(node, method: str, path: str) -> tuple[int, dict]:
    """One REST call of the agent API as NODE's dev agent, through NODE."""
    p = run(SALSA_DEV, "agent", "headers", "--agent-file", str(node.state / "dev-agent.json"), "--insecure",
            "--method", method, "--url", f"{node.url}/api/v1{path}")
    headers = {}
    for line in p.stdout.splitlines():
        name, colon, value = line.partition(":")
        if colon:
            headers[name.strip()] = value.strip()
    conn = http.client.HTTPSConnection("127.0.0.1", node.port, timeout=30, context=ssl._create_unverified_context())
    try:
        conn.request(method, f"/api/v1{path}", headers=headers)
        answer = conn.getresponse()
        return answer.status, json.loads(answer.read() or b"{}")
    finally:
        conn.close()


class Held:
    """`salsa-dev bench relay` with a terminal on `box` opened at DIRECT and held through VIA
    (cluster_relay.py's, on this check's target)."""

    def __init__(self, direct, via):
        self.proc = subprocess.Popen(
            [SALSA_DEV, "bench", "relay", "--direct", direct.url, "--via", via.url, "--insecure",
             "--terminal", "box", "--rounds", "1", "--samples", "3", "--hold-s", "60"],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, stdin=subprocess.DEVNULL, text=True,
            start_new_session=True)
        line = self.proc.stdout.readline()
        if not line:
            raise Fail(f"bench relay ended before it held its terminal: {self.proc.stderr.read()[-1500:]}")
        self.session = json.loads(line)["held"]

    def report(self, within: float, since: float) -> tuple[dict, float]:
        """The bench's report once its session ends, and how long that took from SINCE."""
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


class Push:
    """The harness's push service, and the dev person's subscription there, made through NODE."""

    def __init__(self, w: Path):
        self.port_file = w / "push.port"
        self.proc = subprocess.Popen([sys.executable, "-I", str(ROOT / "tools/harness/push-service"),
                                      "--port-file", str(self.port_file), "--log", str(w / "push.log")],
                                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL,
                                     start_new_session=True)
        wait_for(10, "the push service listening", lambda: self.port_file.exists() and self.port_file.read_text())
        self.url = f"http://127.0.0.1:{self.port_file.read_text().strip()}"

    def subscribe(self, node) -> None:
        status, doc = A.api(node.url, "GET", "/me/push-subscriptions")
        if status != 200:
            raise Fail(f"the server's push key: {status} {doc}")
        req = http.client.HTTPConnection("127.0.0.1", int(self.port_file.read_text()), timeout=10)
        req.request("POST", "/subscribe", body=json.dumps({"key": doc["application_server_key"]}),
                    headers={"content-type": "application/json"})
        sub = json.loads(req.getresponse().read())
        status, doc = A.api(node.url, "POST", "/me/push-subscriptions", sub)
        if status != 201:
            raise Fail(f"the push subscription: {status} {doc}")

    def notes(self, run_id: str) -> list[str]:
        req = http.client.HTTPConnection("127.0.0.1", int(self.port_file.read_text()), timeout=10)
        req.request("GET", "/messages")
        return [m["note"]["kind"] for m in json.loads(req.getresponse().read())
                if m.get("topic") == run_id and m.get("note")]

    def stop(self) -> None:
        if self.proc.poll() is None:
            os.killpg(self.proc.pid, signal.SIGTERM)
            self.proc.wait()


def lost(w: Path, n1, n2, n3, store: Path, push: Push) -> None:
    """Node 2 killed: what it held, ended once or carried on elsewhere; then node 2 back."""
    # On node 2: a terminal held through node 3, an agent's session, a sandbox target and three runs.
    held = Held(n2, n3)
    HELD.append(held)
    p = run(SALSA_DEV, "mcp", "call", "--dev", "--state-dir", str(n2.state), "--insecure", "--open", "box",
            "--open-key", "node-2", "shell_run", json.dumps({"cmd": "printf TWO"}), timeout=90)
    handle = next((l.split(": ", 1)[1].split(" ")[0] for l in p.stderr.splitlines() if l.startswith("session_open")), "")
    run(SALSA, "sandbox", "add", "sbx-n2", "--kind", "vnc", "--url", f"tcp://localhost:{C.free_port()}",
        "--state-dir", str(n2.state), "--ttl-ms", "600000")
    sleeps = agent_run(n2, "box", "wait for the file",
                       "wait_for", "the file", "with", "command", '"test -e /nonexistent-cluster-loss"',
                       "with", "check_every", "2", "with", "until", "12", "say", "It never came.", "done")
    ran = w / "ran"
    # The model calls the command again once the run resumes (the runner hears that the held call
    # may not have run), as runs.sh notify-restart's does.
    holds = agent_run(n2, "held", "append a line", "shell", f"echo once >> {ran}", "shell", f"echo once >> {ran}",
                      "say", "It ran.", "done")
    stops = agent_run(n2, "box", "wait for me", "chat", "Shall I go on?")
    r_sleep, r_held, r_stop = sleeps["run"], holds["run"], stops["run"]
    wait_for(30, "the run asleep", lambda: run_doc(n1, r_sleep).get("state") == "sleeping")
    wait_for(30, "the run held", lambda: run_doc(n1, r_held).get("state") == "waiting")
    wait_for(30, "the run asking", lambda: run_doc(n1, r_stop).get("state") == "asking")
    status, doc = A.api(n1.url, "POST", f"/runs/{r_stop}/stop")
    if status != 200 or doc.get("state") != "stopped":
        raise Fail(f"a stop of node 2's run through node 1: {status} {doc}")
    wait_for(10, "the held run's push note", lambda: push.notes(r_held) == ["confirm"])
    status, waiting = A.api(n1.url, "GET", "/me/waiting")
    old = [a["id"] for a in waiting.get("approvals", [])]
    if len(old) != 1:
        raise Fail(f"the Inbox before node 2's kill: {waiting}")
    until = run_doc(n1, r_sleep)["wait"]["until"]
    entries = C.audit(n1.state)
    mine = {e["subject"] for e in entries if e["action"] == "session.opened"} - {
        e["subject"] for e in entries if e["action"] == "session.closed"}
    on_n2 = {r[0] for r in C.sql(store, "SELECT session FROM session_nodes WHERE node = 'n2'")} & mine
    if held.session not in on_n2 or C.session_of(entries, handle) not in on_n2:
        raise Fail(f"node 2's open sessions {sorted(on_n2)} lack the terminal {held.session} or the agent's")
    print(f"ok: on node 2 a terminal held through node 3, an agent's session, a sandbox target, and runs asleep, "
          f"held and stopped ({len(on_n2)} sessions open)")

    # 1. Killed.
    at = time.monotonic()
    die(n2)
    report, took = held.report(5, at)
    if report.get("closed") != "node_lost":
        raise Fail(f"the page held through node 3: {report.get('closed')} after {took:.2f} s, want node_lost")

    def closed() -> dict[str, list[str]]:
        out: dict[str, list[str]] = {}
        for e in C.audit(n1.state):
            if e["action"] == "session.closed" and e["subject"] in on_n2:
                out.setdefault(e["subject"], []).append((e.get("detail") or {}).get("reason"))
        return out
    wait_for(10, "node 2's sessions closed", lambda: set(closed()) == on_n2)
    took = time.monotonic() - at
    if any(r != ["node_lost"] for r in closed().values()):
        raise Fail(f"node 2's sessions closed {closed()}: each once, node_lost")
    if gave_up((n1, n3)) not in ([1], [3]):
        raise Fail(f"the nodes that say they gave node 2 up: {gave_up((n1, n3))}, want one")
    status, live = A.api(n1.url, "GET", "/live-sessions")
    if status != 200 or {i["id"] for i in live.get("items", [])} & on_n2:
        raise Fail(f"Live still lists node 2's sessions: {status} {json.dumps(live)[:600]}")
    status, doc = A.api(n1.url, "POST", "/launches", {"resume": held.session, "viewer": "v-1"})
    if status not in (200, 201):
        raise Fail(f"a launch that resumes node 2's terminal through node 1: {status} {doc}, want a ticket "
                   "(the page is told node_lost)")
    status, doc = rest(n1, "POST", f"/sessions/{handle}/jobs/j-000000000000000000000000")
    if status != 410 or (doc.get("error") or {}).get("code") != "session_expired":
        raise Fail(f"node 2's agent handle through node 1: {status} {doc}, want 410 session_expired")
    removed = [(e.get("detail") or {}).get("reason") for e in C.audit(n1.state)
               if e["action"] == "target.removed" and e["subject"] == "sbx-n2"]
    if removed != ["node_lost"]:
        raise Fail(f"node 2's sandbox target removed {removed}, want once, node_lost")
    print(f"ok: node 2 killed: the page through node 3 heard node_lost; node {gave_up((n1, n3))[0]} alone closed "
          f"its {len(on_n2)} sessions node_lost, once, within {took:.1f} s; Live lists none; a resume's launch "
          "is a ticket; its agent's handle is 410 session_expired, its sandbox target removed node_lost")

    # 2. Its runs.
    wait_for(20, "node 2's runs going driven by another node",
             lambda: driver(store, r_sleep) not in (None, "n2") and driver(store, r_held) not in (None, "n2"))
    if driver(store, r_stop) != "n2" or "resumed" in kinds(n1, r_stop) or run_doc(n1, r_stop).get("state") != "stopped":
        raise Fail(f"the stopped run: {run_doc(n1, r_stop).get('state')}, driven by {driver(store, r_stop)}, "
                   f"{kinds(n1, r_stop)}")
    wait_for(30, "the held run held again", lambda: run_doc(n1, r_held).get("state") == "waiting"
             and "resumed" in kinds(n1, r_held))
    status, waiting = A.api(n3.url, "GET", "/me/waiting")
    new = [a["id"] for a in waiting.get("approvals", [])]
    if len(new) != 1 or new == old:
        raise Fail(f"the Inbox after node 2's loss: {new} (before: {old}), want one new entry")
    status, doc = A.api(n3.url, "GET", f"/me/approvals/{old[0]}")
    if status != 404:
        raise Fail(f"node 2's old confirmation: {status} {doc}, want 404")
    status, doc = A.api(n3.url, "POST", f"/me/approvals/{new[0]}", {"decision": "confirm"})
    if status != 200:
        raise Fail(f"confirming the call held again: {status} {doc}")
    wait_for(30, "the held run done", lambda: run_doc(n1, r_held).get("state") == "done")
    if ran.read_text() != "once\n":
        raise Fail(f"the held command ran {ran.read_text()!r}, want once")
    notes = push.notes(r_held)
    if notes.count("confirm") != 1:
        raise Fail(f"the held run's push notes: {notes}, want one confirm")
    print(f"ok: the held run was held again on node {driver(store, r_held)[1:]}, one Inbox entry, no second push "
          f"note ({notes}); confirmed, it ran once; the stopped one stays stopped")
    wait_for(30, "the sleeping run done", lambda: run_doc(n1, r_sleep).get("state") == "done")
    evs = events(n1, r_sleep)
    woke = [e for e in evs if e["kind"] == "woke"]
    resumed = [e for e in evs if e["kind"] == "resumed"]
    if len(woke) != 1 or len(resumed) != 1 or when(woke[0]["at"]) < when(until):
        raise Fail(f"the sleeping run: resumed {len(resumed)}, woke {[e['at'] for e in woke]} (until {until})")
    after_wait = [r for r in vendor_requests(sleeps) if r.get("n") == 1]
    if len(after_wait) != 1:
        raise Fail(f"the sleeping run's model was asked {len(after_wait)} times after its wait, want once")
    print(f"ok: the sleeping run, driven by node {driver(store, r_sleep)[1:]} with one resumed, woke once when its "
          f"wait ran out ({woke[0]['at']}, until {until}); its model asked once after it")

    # 3. Node 2 back: itself, taking back nothing, closing nothing again.
    drivers = {r: driver(store, r) for r in (r_sleep, r_held, r_stop)}
    count = len(C.audit(n1.state))
    n2.start()
    n2.ready()
    names = C.nodes(n1.state)
    if names.get("n2", {}).get("state") != "serving":
        raise Fail(f"node 2 after its start: {names.get('n2')}")
    again = {r: driver(store, r) for r in drivers}
    later = [e for e in C.audit(n1.state)[count:] if e["action"] == "session.closed"]
    if again != drivers or later:
        raise Fail(f"node 2's start: runs' nodes {again} (were {drivers}), sessions closed {later}")
    print("ok: node 2 started again as itself: it took back no run and closed no session again")


def paused(w: Path, n1, n2, n3, store: Path) -> None:
    """Node 2 stopped longer than the others wait, then continued; then all three paused together."""
    ran = w / "ran-paused"
    asks = agent_run(n2, "box", "list the files", "chat", "Which folder?",
                     "shell", f"echo once >> {ran}", "say", "Listed.", "done")
    r = asks["run"]
    wait_for(30, "node 2's run asking", lambda: run_doc(n1, r).get("state") == "asking")
    mark = n2.log.stat().st_size
    signal_node(n2, signal.SIGSTOP)
    try:
        wait_for(LOST_AFTER_S + 15, "node 2's run driven by another node", lambda: driver(store, r) not in ("n2", None))
        wait_for(20, "the run resumed and asking there", lambda: "resumed" in kinds(n1, r)
                 and run_doc(n1, r).get("state") == "asking")
        status, doc = A.api(n1.url, "POST", f"/runs/{r}/messages", {"text": "The home folder."})
        if status != 200:
            raise Fail(f"the reply through node 1: {status} {doc}")
        wait_for(30, "the run done on its new node", lambda: run_doc(n1, r).get("state") == "done")
    finally:
        signal_node(n2, signal.SIGCONT)

    def restarted() -> bool:
        with open(n2.log, "rb") as log:
            log.seek(mark)
            text = log.read()
        return b"gave this node" in text and b"another edge is ready" in text
    wait_for(30, "node 2, continued, finding itself given up and starting its edge again", restarted)
    wait_for(20, "node 2 up again", lambda: C.nodes(n1.state).get("n2", {}).get("state") == "serving")
    if ran.read_text() != "once\n" or kinds(n1, r).count("resumed") != 1 or driver(store, r) == "n2":
        raise Fail(f"after node 2 continued: the command ran {ran.read_text()!r}, the run has "
                   f"{kinds(n1, r).count('resumed')} resumed, driven by {driver(store, r)}")
    print(f"ok: node 2 stopped past the others' wait: node {driver(store, r)[1:]} drove its run to done, the command "
          "run once; node 2, continued, found itself given up, started its edge again and acted on nothing")

    # All three paused together, longer than the others wait: no one is given up.
    count = len(C.audit(n1.state))
    marks = {n.i: n.log.stat().st_size for n in (n1, n2, n3)}
    for n in (n1, n2, n3):
        signal_node(n, signal.SIGSTOP)
    try:
        time.sleep(LOST_AFTER_S * 2 + 2)
    finally:
        for n in (n1, n2, n3):
            signal_node(n, signal.SIGCONT)
    deadline = time.monotonic() + LOST_AFTER_S * 2 + 2
    while time.monotonic() < deadline:
        for n in (n1, n2, n3):
            with open(n.log, "rb") as log:
                log.seek(marks[n.i])
                if GAVE_UP in log.read():
                    raise Fail(f"node {n.i} gave a node up after the three were paused together")
        time.sleep(0.2)
    lost_now = [e for e in C.audit(n1.state)[count:]
                if e["action"] == "session.closed" and (e.get("detail") or {}).get("reason") == "node_lost"]
    if lost_now or any(n["state"] != "serving" for n in C.nodes(n1.state).values()):
        raise Fail(f"after a pause of all three: {lost_now}, nodes {C.nodes(n1.state)}")
    print(f"ok: the three nodes paused together for {LOST_AFTER_S * 2 + 2} s: no node gave another up")


def main() -> int:
    argv = sys.argv[1:]
    pausing = "--pause" in argv
    C.use_store([a for a in argv if a != "--pause"])
    w = Path(tempfile.mkdtemp(prefix="cluster-loss-", dir=os.environ.get("GATE_TMP")))
    started: list = []
    procs: list = []
    push = None
    status = 1
    try:
        store = w / "shared/salsa.db"
        store.parent.mkdir()
        first = w / "node1"
        first.mkdir(mode=0o700)
        ca = run(SALSA, "ca", "show", "--state-dir", str(first)).stdout
        (w / "user-ca.pub").write_text(ca)
        sshd = subprocess.Popen([SALSA_DEV, "testenv", "sshd", "--json", "--user-ca", str(w / "user-ca.pub"),
                                 "--target", "box", "--target", "held"], stdout=subprocess.PIPE,
                                stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL, text=True, start_new_session=True)
        procs.append(sshd)
        info = json.loads(sshd.stdout.readline())
        push = Push(w)
        target = f"[notify]\npush_services = [\"{push.url}\"]\n\n" + "".join(
            f"[[target]]\nname = \"{name}\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = {info['port']}\n"
            f"user = {json.dumps(info['user'])}\nhost_key_sha256 = {json.dumps(info['host_key_sha256'])}\n{tags}\n"
            for name, tags in (("box", ""), ("held", "tags = [\"prod\"]\n")))
        extra = f"dev_lost_after_s = {LOST_AFTER_S}\n"
        n1, n2, n3 = (C.Node(w, i, store, target, extra) for i in (1, 2, 3))
        started += [n1, n2, n3]
        n1.start()
        n1.ready()
        for n in (n2, n3):
            n.start_args = ["--join", C.join_token(n1.state)]
            n.start()
        for n in (n2, n3):
            n.ready()
        push.subscribe(n1)
        if pausing:
            paused(w, n1, n2, n3, store)
        else:
            lost(w, n1, n2, n3, store, push)
        failed = stop_started()
        if failed:
            raise Fail(f"agent-run --stop failed: {failed}")
        status = 0
        print("ok: cluster-node-loss" + (" (paused)" if pausing else ""))
    except Fail as e:
        print(f"FAIL: {e}")
        for node in started:
            print(f"--- node {node.i}'s log, its end:\n{node.tail()}")
        stop_started()
    finally:
        for h in HELD:
            h.stop()
        for node in started:
            if node.proc and node.proc.poll() is None:
                signal_node(node, signal.SIGCONT)
            node.kill(signal.SIGTERM)
        if push:
            push.stop()
        for p in procs:
            if p.poll() is None:
                os.killpg(p.pid, signal.SIGTERM)
                p.wait()
        shutil.rmtree(w, ignore_errors=True)
    return status


if __name__ == "__main__":
    sys.exit(main())
