#!/usr/bin/env python3
"""A run's desktop session opened again, black-box: an agent run whose desktop session ends under
it opens it again at its next act, as a resumed run does, and says so in its events; an open of a
desktop whose computer is linking again waits for its link.

On one node the run starts with the client stopped: its open waits for the link (a
`target_unavailable: … is linking again` event of `session_open`), and the client is started again
once it does.

A client target `box`, its Salsa client the build's `salsa-client --vnc test-pattern`, and a run on
it on the fake LLM provider (tools/harness/agent-run, checks/app/vendor.py): `click`, then a
`click` whose answer is held, the same `click` again (the model heard it didn't run), then `done`. While the model "thinks" (the held answer):

- `--nodes 1` (the default): one `salsa serve --dev`. The client is stopped (SIGTERM), the held
  answer let go, and the client started again only once the run's act waits for its link: the
  run goes on.
- `--nodes 3`: three `salsa serve --dev` on one SQLite store, nodes 2 and 3 joined,
  as `just dev-cluster`'s. The client links to node 1, which carries the desktop's stream to the
  run at node 3. Node 1 is killed (SIGKILL, as a machine dies), the held answer let go, and node 1
  started again once the run's act waits for the link (its open asked node 1, which didn't
  answer): the client links to it again within its backoff, and the run goes on.

Either way the run ends `done` with two clicks run, and its events say once that it waits for the
link and once what came of its session: connected again (it was suspended: its act is refused as
stale, and the model looks and clicks again), or `session_expired: the session on box ended under
the run: it opens it again`, then a `session` event of a new handle, the model told that Salsa
opened it again, with the screen now. It prints `ok: …` lines, or
`FAIL: …` and exits 1.
"""

from __future__ import annotations

import argparse
import importlib.machinery
import importlib.util
import json
import os
import shutil
import signal
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent


def load(name: str, path: Path):
    if name in sys.modules:
        return sys.modules[name]
    loader = importlib.machinery.SourceFileLoader(name, str(path))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    loader.exec_module(module)
    return module


C = load("salsa_cluster_check", HERE / "cluster.py")
K = load("salsa_cluster_clients_check", HERE / "cluster_clients.py")
Fail, run, wait_for, SALSA, AGENT_RUN = C.Fail, C.run, C.wait_for, C.SALSA, C.AGENT_RUN
A = C.agent_run_module()

# What the run's events and the model hear of it (crates/salsa-edge/src/runs, runner/anthropic.rs).
ENDED = "session_expired: the session on box ended under the run: it opens it again"
HEARD = "the session on box ended under the run, and Salsa opened it again"
AGAIN = "the session on box lost its connection under the run: Salsa connected it again"
# What the edge logs when an agent's desktop session ends.
SESSION_ENDED = "the agent desktop session ended"
WAITS = "target_unavailable: the Salsa client of box is linking again: the run waits for it, at most 90 s"


def events(node, run_id: str) -> list[dict]:
    status, doc = A.api(node.url, "GET", f"/runs/{run_id}/events")
    if status != 200:
        raise Fail(f"node {node.i}'s run_events of {run_id}: {status} {doc}")
    return doc["events"]


def clicks(evs: list[dict]) -> int:
    """How many of the run's clicks ran."""
    return sum(1 for e in evs if e["kind"] == "result" and e["detail"].get("tool") == "act"
               and e["detail"].get("ok") and e["text"] != AGAIN)


def cmdline(pid: int) -> str:
    try:
        return Path(f"/proc/{pid}/cmdline").read_bytes().replace(b"\0", b" ").decode(errors="replace")
    except OSError:
        return ""


def requests(out: dict) -> list[dict]:
    log = Path(out["log"])
    return [json.loads(l) for l in log.read_text().splitlines() if l.strip()] if log.exists() else []


def main() -> int:
    p = argparse.ArgumentParser()
    p.add_argument("--nodes", type=int, choices=(1, 3), default=1)
    a = p.parse_args()
    if not os.access(K.CLIENT, os.X_OK):
        raise SystemExit(f"{K.CLIENT} is missing (the build.release check builds it)")
    w = Path(tempfile.mkdtemp(prefix="client-reopen-", dir=os.environ.get("GATE_TMP")))
    nodes: list = []
    clients: list = []
    started: dict | None = None
    status = 1
    try:
        store = w / "shared/salsa.db"
        store.parent.mkdir()
        nodes = [C.Node(w, i, store, "") for i in range(1, a.nodes + 1)]
        first = nodes[0]
        first.start()
        first.ready()
        for n in nodes[1:]:
            n.start_args = ["--join", C.join_token(first.state)]
            n.start()
        for n in nodes[1:]:
            n.ready()
        run(SALSA, "target", "add", "box", "--kind", "vnc", "--client", "--state-dir", str(first.state))
        code = run(SALSA, "target", "code", "box", "--state-dir", str(first.state)).stdout.splitlines()[0]
        pin = next(line.split("sha256=", 1)[1][:64] for line in first.log.read_text().splitlines()
                   if "self-signed certificate sha256=" in line)
        config = w / "client.json"
        client = K.Client(w, "a", ["enrol", first.url, code, "--pin", pin, "--vnc", "test-pattern",
                                   "--config", str(config)])
        clients.append(client)
        client.wait_linked()
        at = nodes[-1]
        if a.nodes > 1:
            # The run on node 3, the client's link on node 1, which carries its desktop's stream.
            wait_for(5, "the client's link placed at n1", lambda: K.linked(store) == "n1")

        release, ended_too = w / "release", w / "release-2"
        steps = ["click", "10", "10", "click", "20", "20", "click", "20", "20"]
        holds = ["--hold", f"1:{release}"]
        if a.nodes == 1:
            steps += ["click", "30", "30", "click", "30", "30"]
            holds += ["--hold", f"3:{ended_too}"]
            # 0. The run starts while the computer's link is lost: its open waits for the link.
            client.stop()
        p = run(sys.executable, "-I", str(AGENT_RUN), "box", "Click.", "--url", at.url, *holds, "--",
                *steps, "say", "Clicked.", "done", timeout=120)
        started = json.loads(p.stdout)
        run_id = started["run"]
        if a.nodes == 1:
            t = time.monotonic()
            wait_for(30, "the run's open waiting for the client's link",
                     lambda: any(e["text"] == WAITS and e["detail"].get("tool") == "session_open"
                                 for e in events(at, run_id)))
            client = K.Client(w, "open", ["run", "--config", str(config)])
            clients.append(client)
            client.wait_linked()
            print(f"ok: the run started with the client stopped, its open waited for the link, and the client "
                  f"started again {time.monotonic() - t:.1f} s on")
        # The first click ran, and the model was asked for the next: its answer is held.
        wait_for(30, "the run's second request to its model", lambda: len(requests(started)) >= 2)
        first_handle = next(e["detail"]["handle"] for e in events(at, run_id) if e["kind"] == "session")

        # 1. The computer's link lost under the run: its next act waits for the link, and its
        # session (suspended) is connected again.
        def waits() -> int:
            return sum(e["text"] == WAITS for e in events(at, run_id))
        waited = waits()  # the open's, on one node (0)
        t = time.monotonic()
        if a.nodes == 1:
            client.stop()
            release.touch()
            wait_for(30, "the run's act waiting for the client's link",
                     lambda: waits() > waited)
            client = K.Client(w, "b", ["run", "--config", str(config)])
            clients.append(client)
            client.wait_linked()
            print(f"ok: the client stopped under the run, whose next act waited for its link, and started "
                  f"again {time.monotonic() - t:.1f} s on")
        else:
            first.kill()
            release.touch()
            wait_for(30, "the run's act waiting for the client's link",
                     lambda: waits() > waited)
            first.start()
            first.ready()
            client.wait_linked(2, seconds=30)
            print(f"ok: node 1, which held the client's link, killed under the run on node 3, whose next act "
                  f"waited for the link, and started again: the client linked again {time.monotonic() - t:.1f} s on")
        wait_for(60, "the run's fourth request to its model", lambda: len(requests(started)) >= 4)
        evs = events(at, run_id)
        said = [(e["kind"], e["text"]) for e in evs]
        texts = [e["text"] for e in evs]
        # On one node, its open waited too (0).
        if texts.count(WAITS) != (2 if a.nodes == 1 else 1) or texts.count(AGAIN) != 1 or ENDED in texts:
            raise Fail(f"its events don't say once that it waited for the link and connected its session "
                       f"again: {said}")
        if clicks(evs) != 2:
            raise Fail(f"{clicks(evs)} clicks ran, not 2 (the one after the session was connected again is "
                       f"refused as stale, and sent again once the model looked): {said}")
        print(f"ok: its session was connected again ({first_handle}) at its next act, which its events say, "
              f"and the model's clicks went on")

        # 2. On one node, the session itself ended under the run (its processes killed, as one that
        # fails): the runner opens it again at its next act, and the model hears so with its screen.
        if a.nodes == 1:
            since = first.log.stat().st_size
            ours = [pid for pid, _ in C.session_processes(first.proc.pid) if " adapter --session s-" in cmdline(pid)]
            if not ours:
                raise Fail(f"no adapter of the run's session under node 1: {C.session_processes(first.proc.pid)}")
            for pid in ours:
                os.kill(pid, signal.SIGKILL)
            wait_for(30, "the session's end in node 1's log",
                     lambda: SESSION_ENDED in first.log.read_bytes()[since:].decode(errors="replace"))
            ended_too.touch()

        def state() -> str | None:
            return next((r["state"] for r in A.api(at.url, "GET", "/runs")[1].get("items", [])
                         if r["id"] == run_id), None)
        wait_for(120, "the run's end", lambda: state() not in (None, "running", "waiting", "starting"))
        evs = events(at, run_id)
        said = [(e["kind"], e["text"]) for e in evs]
        texts = [e["text"] for e in evs]
        if state() != "done":
            raise Fail(f"the run ended {state()}, not done: {said}")
        if a.nodes == 1:
            if texts.count(ENDED) != 1:
                raise Fail(f"its events don't say once that its session ended under it: {said}")
            after = [e for e in evs[texts.index(ENDED):] if e["kind"] == "session"]
            if not after or after[0]["detail"]["handle"] == first_handle:
                raise Fail(f"no session of a new handle after the session ended: {said}")
            heard = json.dumps(requests(started)[4])
            if HEARD not in heard or '"type": "image"' not in heard:
                raise Fail(f"the model didn't hear that Salsa opened the session again, with its screen: "
                           f"{heard[-800:]}")
            if clicks(evs) != 3:
                raise Fail(f"{clicks(evs)} clicks ran, not 3 (the one the ended session refused is sent again): "
                           f"{said}")
            print(f"ok: its session ended under it: at its next act the run opened it again ({first_handle} then "
                  f"{after[0]['detail']['handle']}), its events say so, and the model heard so with the screen")
        print(f"ok: the run ended done, with {clicks(evs)} clicks run")
        status = 0
    except Fail as e:
        print(f"FAIL: {e}")
        for n in nodes:
            print(f"--- node {n.i}'s log:\n{n.tail()}")
        for c in clients:
            print(f"--- client {c.name}:\n{c.tail()}")
    finally:
        if started:
            run(sys.executable, "-I", str(AGENT_RUN), "--stop", json.dumps(started), "--rm", check=False,
                timeout=60)
        for c in clients:
            try:
                c.stop()
            except Exception:
                pass
        for n in nodes:
            n.kill(signal.SIGTERM)
        if status == 0:
            shutil.rmtree(w, ignore_errors=True)
    return status


if __name__ == "__main__":
    sys.exit(main())
