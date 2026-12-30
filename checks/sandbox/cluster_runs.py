#!/usr/bin/env python3
"""Runs, black-box: agent runs across nodes. Two `salsa serve --dev` on one SQLite store
(`[store] path`), node 2 joined with a token, a test sshd (`dev-ssh`), and runs on the
fake LLM provider (tools/harness/agent-run, checks/app/vendor.py). With `--postgres` (under
`tools/pg-scratch run`) the store is a Postgres database: cluster.py's `use_store`.

1. A run started at node 1 that asks the person (`chat`) is listed by node 2 (from the store),
   asking. A follower of its events at node 2 hears the person's reply, sent through node 2 and
   carried to node 1, within a second; the run goes on with it, at node 1, to done, which node 2
   lists. Its events read through node 2 are node 1's, in order.
2. Another run at node 1, which opens its session on dev-ssh there (a `shell` step) and asks: the
   person's Inbox at node 2 (`GET /me/waiting`) lists the run and its agent's session as node 1's
   does. Stopped through node 2: it ends `stopped` on node 1, the stop's
   answer says so, and node 2's Inbox lists its session no more.
3. The dev user's runs going are counted across the nodes: 16 started, at node 1 and node 2 in
   turn, and the 17th is refused at either, `you have 16 runs going`; one stopped through the other
   node makes room for one more.
4. A run at node 1 that sleeps (`wait_for`, a check every 2 s for 6 s) over a kill -9 and a start of
   node 1 wakes once its wait runs out, not before, and once: one `woke` event, and one request to
   its model after the wait. Node 2 never drives it.
5. A start's key (`start_key`), with a third node: ten pairs of starts, each pair at once through
   nodes 1 and 2 with one key, are one run each, one answer 201 and the other 200. Three times, node
   1 is killed (-9) as soon as the store has the run it was asked for, whether or not its answer had
   come: the same start through node 3 is answered with that run, and through node 1 once it is
   started again. The key with another task is refused, 409, naming the run. And CUTS callers close
   their connection to node 1 without their answer, from 0 ms after they asked on: whatever had
   begun is driven, to the question its model asks, and node 3 finds it by the key.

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
import threading
import time
import urllib.parse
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
A = C.agent_run_module()

# How many callers go without their answer (5).
CUTS = 10


# What agent-run started, each stopped once at the end: its run, its vendor and its provider.
STARTED: list[dict] = []


def agent_run(node, task: str, *steps: str, no_run: bool = False) -> dict:
    """A run on dev-ssh at NODE on a fake provider of its own, with the transcript STEPS (or, with
    NO_RUN, the provider alone): agent-run's JSON."""
    args = [sys.executable, "-I", str(AGENT_RUN)]
    args += ["--no-run"] if no_run else ["dev-ssh", task]
    p = run(*args, "--url", node.url, "--", *steps, timeout=120)
    out = json.loads(p.stdout)
    STARTED.append(out)
    return out


def stop_started() -> None:
    """agent-run --stop --rm of each run it started (the run, its vendor, its provider, its files)."""
    while STARTED:
        out = STARTED.pop()
        run(sys.executable, "-I", str(AGENT_RUN), "--stop", json.dumps(out), "--rm", timeout=60)


def runs(node, query: str = "") -> list[dict]:
    status, doc = A.api(node.url, "GET", f"/runs{query}")
    if status != 200:
        raise Fail(f"node {node.i}'s run_list: {status} {doc}")
    return doc["items"]


def cut_start(node, key: str, task: str, provider: str, after: float) -> None:
    """Asks `node` for a run and closes the connection `after` seconds later, its answer unread."""
    url = urllib.parse.urlsplit(node.url)
    context = ssl.create_default_context()
    context.check_hostname, context.verify_mode = False, ssl.CERT_NONE
    link = http.client.HTTPSConnection(url.hostname, url.port, timeout=30, context=context)
    try:
        body = {"task": task, "target": "dev-ssh", "provider": provider, "start_key": key}
        link.request("POST", "/api/v1/runs", json.dumps(body),
                     {"content-type": "application/json", "sec-fetch-site": "same-origin"})
        time.sleep(after)
    finally:
        link.close()


def state_of(node, run_id: str) -> str | None:
    return next((r["state"] for r in runs(node) if r["id"] == run_id), None)


def events(node, run_id: str, after: int | None = None, wait_ms: int = 0) -> dict:
    q = [] if after is None else [f"after={after}"]
    if wait_ms:
        q.append(f"wait_ms={wait_ms}")
    path = f"/runs/{run_id}/events" + ("?" + "&".join(q) if q else "")
    status, doc = A.api(node.url, "GET", path)
    if status != 200:
        raise Fail(f"node {node.i}'s run_events of {run_id}: {status} {doc}")
    return doc


def waiting(node) -> dict:
    """What waits for the person, as NODE's Inbox reads it (`waiting_get`)."""
    status, doc = A.api(node.url, "GET", "/me/waiting")
    if status != 200:
        raise Fail(f"node {node.i}'s waiting_get: {status} {doc}")
    return doc


def run_sessions(doc: dict, run_id: str) -> list[dict]:
    """The sessions of the run RUN_ID's agent in a `waiting_get` answer."""
    return [s for s in doc["sessions"] if s["agent"].startswith(f"{run_id}/for:")]


def when(rfc3339: str) -> datetime.datetime:
    return datetime.datetime.fromisoformat(rfc3339.replace("Z", "+00:00"))


def vendor_requests(out: dict) -> list[dict]:
    log = Path(out["log"])
    return [json.loads(l) for l in log.read_text().splitlines() if l.strip()] if log.exists() else []


def main() -> int:
    C.use_store(sys.argv[1:])
    w = Path(tempfile.mkdtemp(prefix="cluster-runs-", dir=os.environ.get("GATE_TMP")))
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
        info = json.loads(sshd.stdout.readline())
        target = ("[[target]]\nname = \"dev-ssh\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\n"
                  f"port = {info['port']}\nuser = {json.dumps(info['user'])}\n"
                  f"host_key_sha256 = {json.dumps(info['host_key_sha256'])}\n")
        n1, n2 = C.Node(w, 1, store, target), C.Node(w, 2, store, target)
        started += [n1, n2]
        n1.start()
        n1.ready()
        n2.start_args = ["--join", C.join_token(n1.state)]
        n2.start()
        n2.ready()

        # 1. Asking at node 1; listed, followed and answered through node 2.
        asks = agent_run(n1, "list the files", "chat", "Which folder?", "say", "Listed.", "done")
        r1 = asks["run"]
        wait_for(30, "node 2 listing node 1's run, asking", lambda: state_of(n2, r1) == "asking")
        after = events(n2, r1)["after"]
        heard: dict = {}

        def follow() -> None:
            heard["doc"] = events(n2, r1, after=after, wait_ms=20000)
            heard["at"] = time.monotonic()

        follower = threading.Thread(target=follow)
        follower.start()
        time.sleep(0.5)
        status_code, said = A.api(n2.url, "POST", f"/runs/{r1}/messages", {"text": "The home folder."})
        sent = time.monotonic()
        if status_code != 200 or said.get("kind") != "message":
            raise Fail(f"a reply through node 2: {status_code} {said}")
        follower.join(timeout=30)
        texts = [e["text"] for e in heard.get("doc", {}).get("events", [])]
        if "The home folder." not in texts:
            raise Fail(f"node 2's follower heard {texts}, not the reply")
        took = heard["at"] - sent
        if took > 1.0:
            raise Fail(f"node 2's follower heard the reply {took:.2f} s after it was sent, over 1 s")
        print(f"ok: node 2 lists node 1's run asking; a reply through node 2 reaches it, and node 2's "
              f"follower hears it {took * 1000:.0f} ms after")
        wait_for(30, "node 1's run done after the reply, as node 2 lists it", lambda: state_of(n2, r1) == "done")
        kinds = [e["kind"] for e in events(n2, r1)["events"]]
        mine = [e["kind"] for e in events(n1, r1)["events"]]
        if kinds != mine or kinds[0] != "started" or kinds[-1] != "ended" or "message" not in kinds:
            raise Fail(f"its events through node 2 {kinds}, through node 1 {mine}")
        print(f"ok: it goes on with the reply to done; its events through node 2 are node 1's ({len(kinds)})")

        # 2. Stopped through node 2.
        stops = agent_run(n1, "wait for me", "shell", "echo here", "chat", "Shall I go on?")
        r2 = stops["run"]
        wait_for(30, "the second run asking", lambda: state_of(n2, r2) == "asking")
        seen: dict = {}

        def listed_alike() -> bool:
            there, here = waiting(n1), waiting(n2)
            seen.update(there=run_sessions(there, r2), here=run_sessions(here, r2),
                        runs=[r["id"] for r in here["runs"]])
            return len(seen["there"]) == 1 and seen["here"] == seen["there"] and r2 in seen["runs"]
        try:
            wait_for(10, "node 2's Inbox listing node 1's run and its session as node 1's does", listed_alike)
        except Fail as e:
            raise Fail(f"{e}: node 1 lists {seen.get('there')}, node 2 {seen.get('here')}, "
                       f"node 2's runs {seen.get('runs')}") from None
        if seen["here"][0]["target"] != "dev-ssh" or seen["here"][0]["kind"] != "ssh":
            raise Fail(f"node 2 lists the run's session as {seen['here'][0]}")
        print(f"ok: node 2's Inbox lists node 1's run and its agent's session "
              f"{seen['here'][0]['handle']} as node 1's does")
        status_code, stopped = A.api(n2.url, "POST", f"/runs/{r2}/stop")
        if status_code != 200 or stopped.get("state") != "stopped":
            raise Fail(f"a stop through node 2: {status_code} {stopped}")
        if state_of(n1, r2) != "stopped":
            raise Fail(f"node 1 says its run is {state_of(n1, r2)} after the stop through node 2")
        wait_for(10, "node 2's Inbox listing the stopped run's session no more",
                 lambda: not run_sessions(waiting(n2), r2))
        print("ok: a run at node 1 stopped through node 2 ends stopped, and its session leaves node 2's Inbox")

        # 3. Sixteen going over both nodes; the 17th refused at either.
        many = agent_run(n1, "", *(["chat", "Waiting."] * 17), no_run=True)
        # Its key, set through node 1, reaches node 2's vault at its next look at the store
        # (within a second or so), which its keys process logs by the entry's name.
        def has_key() -> bool:
            with open(n2.log, "rb") as log:
                log.seek(n2.since)
                return any(b"the vault took the other nodes' changes" in line
                           and f"provider/{many['provider']}".encode() in line for line in log)
        wait_for(15, "the provider's key in node 2's vault", has_key)
        going: list[str] = []
        for k in range(16):
            node = (n1, n2)[k % 2]
            status_code, doc = A.api(node.url, "POST", "/runs",
                                     {"task": f"run {k}", "target": "dev-ssh", "provider": many["provider"]})
            if status_code != 201:
                raise Fail(f"run {k + 1} of 16 at node {node.i}: {status_code} {doc}")
            going.append(doc["id"])
        for node in (n1, n2):
            status_code, doc = A.api(node.url, "POST", "/runs",
                                     {"task": "one more", "target": "dev-ssh", "provider": many["provider"]})
            if status_code != 400 or "16 runs going" not in doc.get("detail", ""):
                states = {r["id"]: (r["state"], r["summary"]) for r in runs(n2)}
                raise Fail(f"the 17th run at node {node.i}: {status_code} {doc}; the 16 are "
                           f"{[states.get(r) for r in going]}")
        listed = [r["id"] for r in runs(n2, "?ended=false")]
        if sorted(listed) != sorted(going):
            raise Fail(f"node 2's runs going {len(listed)}, want the 16")
        status_code, doc = A.api(n2.url, "POST", f"/runs/{going[0]}/stop")
        if status_code != 200 or doc.get("state") != "stopped":
            raise Fail(f"a stop through node 2 of node 1's run: {status_code} {doc}")
        status_code, doc = A.api(n1.url, "POST", "/runs",
                                 {"task": "room now", "target": "dev-ssh", "provider": many["provider"]})
        if status_code != 201:
            raise Fail(f"a run after one stopped: {status_code} {doc}")
        going = going[1:] + [doc["id"]]
        print("ok: 16 runs going over two nodes; the 17th refused at either; one stopped makes room")
        for k, r in enumerate(going):
            status_code, doc = A.api((n1, n2)[k % 2].url, "POST", f"/runs/{r}/stop")
            if status_code != 200 or doc.get("state") != "stopped":
                raise Fail(f"stopping run {r}: {status_code} {doc}")

        # 4. Asleep over node 1's restart: it wakes when its wait runs out, once.
        sleeps = agent_run(n1, "wait for the file",
                           "wait_for", "the file", "with", "command", '"test -e /nonexistent-cluster-runs"',
                           "with", "check_every", "2", "with", "until", "6", "say", "It never came.", "done")
        r4 = sleeps["run"]
        wait_for(30, "the run sleeping", lambda: state_of(n2, r4) == "sleeping")
        until = next(r for r in runs(n2) if r["id"] == r4)["wait"]["until"]
        n1.kill(signal.SIGKILL)
        n1.start()
        n1.ready()
        wait_for(40, "the run done after its wait, node 1 started again", lambda: state_of(n2, r4) == "done")
        evs = events(n2, r4)["events"]
        woke = [e for e in evs if e["kind"] == "woke"]
        if len(woke) != 1:
            raise Fail(f"its wait ended {len(woke)} times: {[e['kind'] for e in evs]}")
        woke_at = woke[0]["at"]
        if when(woke_at) < when(until):
            raise Fail(f"it woke at {woke_at}, before its wait ran out at {until}")
        after_wait = [r for r in vendor_requests(sleeps) if r.get("n") == 1]
        if len(after_wait) != 1:
            raise Fail(f"its model was asked {len(after_wait)} times after the wait, want once")
        print(f"ok: a run asleep over node 1's kill and start woke once, when its wait ran out "
              f"(until {until}, woke {woke_at}), and its model was asked once")
        # 5. One run for one key, on whichever nodes and however its first answer was lost.
        keyed = agent_run(n1, "", *(["chat", "Waiting."] * 20), no_run=True)
        n3 = C.Node(w, 3, store, target)
        started.append(n3)
        n3.start_args = ["--join", C.join_token(n1.state)]
        n3.start()
        n3.ready()

        def start_with(node, key: str, task: str) -> tuple[int, dict]:
            body = {"task": task, "target": "dev-ssh", "provider": keyed["provider"], "start_key": key}
            return A.api(node.url, "POST", "/runs", body)

        def stop_run(run_id: str) -> None:
            status_code, doc = A.api(n2.url, "POST", f"/runs/{run_id}/stop")
            if status_code != 200:
                raise Fail(f"stopping run {run_id}: {status_code} {doc}")

        def only(task: str) -> str:
            ids = [r["id"] for r in runs(n2) if r["task"] == task]
            if len(ids) != 1:
                raise Fail(f"{len(ids)} runs of {task!r}, want one")
            return ids[0]

        for k in range(10):
            both = threading.Barrier(2)
            answers: list = [None, None]

            def at_once(i: int, node, k: int = k) -> None:
                both.wait(timeout=10)
                answers[i] = start_with(node, f"pair-{k}", f"pair {k}")

            pair = [threading.Thread(target=at_once, args=(i, node)) for i, node in enumerate((n1, n2))]
            for t in pair:
                t.start()
            for t in pair:
                t.join(timeout=60)
            if None in answers or sorted(a[0] for a in answers) != [200, 201]:
                raise Fail(f"two starts at once with one key: {answers}")
            if {a[1]["id"] for a in answers} != {only(f"pair {k}")}:
                raise Fail(f"two starts at once with one key are two runs: {answers}")
            stop_run(answers[0][1]["id"])
        print("ok: ten pairs of starts at once, each with one key through two nodes, are ten runs")
        lost = 0
        for k in range(3):
            task, got = f"killed {k}", {}

            def ask(task: str = task, k: int = k, got: dict = got) -> None:
                try:
                    got["answer"] = start_with(n1, f"killed-{k}", task)
                except Exception as e:  # its node was killed: no answer
                    got["none"] = repr(e)

            asking = threading.Thread(target=ask)
            asking.start()
            deadline = time.monotonic() + 30
            while not any(r["task"] == task for r in runs(n2)):
                if time.monotonic() > deadline:
                    raise Fail(f"the run of {task!r} wasn't written: {got}")
            n1.kill(signal.SIGKILL)
            asking.join(timeout=90)
            lost += "none" in got
            run_id = only(task)
            for node in (n3, n1):
                if node is n1:
                    n1.start()
                    n1.ready()
                status_code, doc = start_with(node, f"killed-{k}", task)
                if status_code != 200 or doc.get("id") != run_id or only(task) != run_id:
                    raise Fail(f"the start sent again through node {node.i}: {status_code} {doc}, want {run_id}")
            status_code, doc = start_with(n3, f"killed-{k}", "another task")
            if status_code != 409 or run_id not in doc.get("detail", ""):
                raise Fail(f"its key with another task: {status_code} {doc}")
            stop_run(run_id)
        print(f"ok: node 1 killed as the store had its run, 3 times ({lost} answers never came): the same start "
              "through node 3, and through node 1 started again, is that run")
        # A caller that goes without its answer: what it began is driven, and its key finds it.
        begun = 0
        for k in range(CUTS):
            task = f"cut {k}"
            cut_start(n1, f"cut-{k}", task, keyed["provider"], k * 0.003)
            time.sleep(0.5)
            status_code, doc = start_with(n3, f"cut-{k}", task)
            if status_code not in (200, 201) or doc.get("id") != only(task):
                raise Fail(f"the start of {task!r} sent again through node 3: {status_code} {doc}")
            begun += status_code == 200
            run_id = doc["id"]
            wait_for(30, f"the run of {task!r}, whose caller went, asking", lambda r=run_id: state_of(n2, r) == "asking")
            stop_run(run_id)
        if not begun:
            raise Fail(f"no start of {CUTS} had begun when its caller went: the check holds nothing")
        print(f"ok: {CUTS} callers gone 0 to {(CUTS - 1) * 3} ms after they asked node 1: {begun} had begun a run, each is "
              "driven to its question, and the same start through node 3 is that run")
        stop_started()
        status = 0
        print("ok: cluster-runs")
    except Fail as e:
        print(f"FAIL: {e}")
        for n in started:
            print(f"--- node {n.i}'s log:\n{n.tail()}", file=sys.stderr)
    finally:
        # What a failure left: each vendor stopped even when its run's server can't be reached.
        for out in STARTED:
            subprocess.run([sys.executable, "-I", str(AGENT_RUN), "--stop", json.dumps(out), "--rm"],
                           capture_output=True, timeout=60)
        for n in started:
            n.kill(signal.SIGTERM)
        for p in procs:
            if p.poll() is None:
                os.killpg(p.pid, signal.SIGKILL)
                p.wait()
        shutil.rmtree(w, ignore_errors=True)
    return status


if __name__ == "__main__":
    sys.exit(main())
