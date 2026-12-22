#!/usr/bin/env python3
"""Held calls, black-box: a held confirmation is the store's, so any node answers for it.
Two `salsa serve --dev` on one SQLite store (`[store] path`), node 2 joined with a token,
and a test sshd as two targets: `box`, and `held` (tagged prod: policy holds its
commands). With `--postgres` (under `tools/pg-scratch run`) the store is a Postgres database:
cluster.py's `use_store`.

1. A run on node 1 (tools/harness/agent-run, the fake vendor) holds its command. The dev person's
   Inbox at node 2 (`GET /me/waiting`, then `GET /me/approvals/ID`) has it within 2 s of node 1's.
   Confirmed at node 2 (`POST /me/approvals/ID`), the run on node 1 goes on: its command ran
   once, and the run ends done.
2. An agent's call held on node 1 (`salsa-dev mcp call`), confirmed at node 1 and declined at
   node 2 at the same moment: one decision is made (200), and the other is refused 412 `stale`,
   saying what the confirmation is now. The call made again on node 1 does what the decision
   that was made says: it runs, or it is refused `policy_denied`.
3. An agent's call held on node 1, and node 1 restarted (SIGTERM, then its start again): its
   confirmation is gone (404 at node 2, as one server's restart forgets it), the call made again
   is held anew, and node 2's Inbox lists that one alone: one entry to answer, not two and not
   none.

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
Fail, run, wait_for, SALSA, SALSA_DEV, AGENT_RUN = C.Fail, C.run, C.wait_for, C.SALSA, C.SALSA_DEV, C.AGENT_RUN


def held_call(node, cmd: str) -> dict:
    """The dev agent's `shell_run` of CMD on `held` through NODE: its result."""
    p = run(SALSA_DEV, "mcp", "call", "--dev", "--state-dir", str(node.state), "--insecure", "--open", "held",
            "shell_run", json.dumps({"cmd": cmd}), timeout=90)
    return json.loads(p.stdout)


def approval_of(result: dict) -> str:
    sc = result.get("structuredContent") or {}
    if not result.get("isError") or sc.get("code") != "approval_required":
        raise Fail(f"the call wasn't held: {json.dumps(result)[:600]}")
    return sc["approval"]["id"]


def main() -> int:
    C.use_store(sys.argv[1:])
    A = C.agent_run_module()
    w = Path(tempfile.mkdtemp(prefix="cluster-held-", dir=os.environ.get("GATE_TMP")))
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
        n1, n2 = C.Node(w, 1, store, target), C.Node(w, 2, store, target)
        started += [n1, n2]
        n1.start()
        n1.ready()
        n2.start_args = ["--join", C.join_token(n1.state)]
        n2.start()
        n2.ready()

        def pending(node) -> list[str]:
            status, doc = A.api(node.url, "GET", "/me/waiting")
            if status != 200:
                raise Fail(f"node {node.i}'s /me/waiting: {status} {json.dumps(doc)[:400]}")
            return [a["id"] for a in doc["approvals"]]

        # 1. A run on node 1 holds its command; node 2's Inbox has it; confirmed there, it runs once.
        ran = w / "ran"
        cmd = f"echo once >> {ran}"
        p = run(sys.executable, "-I", str(AGENT_RUN), "held", "Append a line", "--url", n1.url,
                "--", "shell", cmd, "say", "It ran.", "done", timeout=120)
        run_json = w / "run.json"
        run_json.write_text(p.stdout)
        run_id = json.loads(p.stdout)["run"]

        def run_doc() -> dict:
            status, doc = A.api(n1.url, "GET", "/runs")
            return next((r for r in doc.get("items", []) if r["id"] == run_id), {})

        wait_for(60, "the run on node 1 waiting for its confirmation", lambda: run_doc().get("state") == "waiting")
        at = time.monotonic()
        wait_for(30, "node 1's Inbox listing the held command", lambda: len(pending(n1)) == 1)
        ap = pending(n1)[0]
        wait_for(2, "node 2's Inbox listing node 1's held command", lambda: pending(n2) == [ap])
        took = time.monotonic() - at
        status_code, item = A.api(n2.url, "GET", f"/me/approvals/{ap}")
        if status_code != 200 or item.get("status") != "pending" or item.get("command") != cmd or item.get("target") != "held":
            raise Fail(f"node 2's confirmation {ap}: {status_code} {json.dumps(item)[:600]}")
        status_code, decided = A.api(n2.url, "POST", f"/me/approvals/{ap}", {"decision": "confirm"})
        if status_code != 200 or decided.get("status") != "confirmed":
            raise Fail(f"the confirmation at node 2: {status_code} {json.dumps(decided)[:400]}")
        wait_for(60, "the run on node 1 ending done once confirmed at node 2", lambda: run_doc().get("state") == "done")
        if not ran.exists() or ran.read_text() != "once\n":
            raise Fail(f"the confirmed command's output: {ran.read_text() if ran.exists() else 'none'!r}, want it once")
        print(f"ok: a run's command held on node 1 is in node 2's Inbox {took:.2f} s after node 1's; "
              "confirmed there, the run on node 1 ran it once and ended done")

        # 2. Confirm at node 1 and decline at node 2 at once: one is made.
        raced = w / "raced"
        rcmd = f"echo raced >> {raced}"
        ap = approval_of(held_call(n1, rcmd))
        wait_for(2, "node 2's Inbox listing the agent's held call", lambda: pending(n2) == [ap])
        with concurrent.futures.ThreadPoolExecutor(2) as pool:
            answers = list(pool.map(lambda nd: A.api(nd[0].url, "POST", f"/me/approvals/{ap}", {"decision": nd[1]}),
                                    [(n1, "confirm"), (n2, "decline")]))
        made = [doc for code, doc in answers if code == 200]
        refused = [doc for code, doc in answers if code == 412]
        if len(made) != 1 or len(refused) != 1 or refused[0].get("code") != "stale" \
                or f"is {made[0]['status']}" not in refused[0].get("detail", ""):
            raise Fail(f"two decisions at once: {json.dumps(answers)[:800]}")
        again = held_call(n1, rcmd)
        if made[0]["status"] == "confirmed":
            if again.get("isError") or not raced.exists():
                raise Fail(f"confirmed, the call again: {json.dumps(again)[:600]}")
        elif (again.get("structuredContent") or {}).get("code") != "policy_denied" or raced.exists():
            raise Fail(f"declined, the call again: {json.dumps(again)[:600]}")
        print(f"ok: confirmed at node 1 and declined at node 2 at once: {made[0]['status']} was made, the other "
              "refused 412 stale; the call again did what was decided")

        # 3. Node 1, where a call is held, restarted: one entry to answer.
        rcmd = f"echo restart >> {w / 'restart'}"
        old = approval_of(held_call(n1, rcmd))
        wait_for(2, "node 2's Inbox listing the held call", lambda: pending(n2) == [old])
        n1.kill(signal.SIGTERM)
        n1.start()
        n1.ready()
        status_code, doc = A.api(n2.url, "GET", f"/me/approvals/{old}")
        if status_code != 404:
            raise Fail(f"node 1's confirmation after its restart, at node 2: {status_code} {json.dumps(doc)[:400]}")
        new = approval_of(held_call(n1, rcmd))
        if new == old or pending(n2) != [new] or pending(n1) != [new]:
            raise Fail(f"after node 1's restart the call held again is {new} (before: {old}); "
                       f"node 2's Inbox lists {pending(n2)}, node 1's {pending(n1)}")
        print("ok: node 1 restarted under a held call: its confirmation is gone at node 2 too, and the call made "
              "again is the one entry both Inboxes list")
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
