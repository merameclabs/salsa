#!/usr/bin/env python3
"""Clients by the thousand, on three nodes: a fleet's links spread over the nodes behind a front, a
node killed moves its links to the others, spread, and sessions on clients picked at random work
before, during and after.

Three `salsa serve --dev` on one SQLite store (`[store] path`; nodes 2 and 3 joined with tokens),
the harness's front (each new connection to the next node in turn, as `just dev-cluster`'s), an
enrolment key, and `salsa-dev fleet --clients N` (default 1,500) through the front:

1. Every client linked, and the store's `client_links` spread over the three nodes: each holds at
   least 70% of a third.
2. Desktops on 7 clients picked at random, through the front and each node: a frame each.
3. Node 1 killed (every process of it at once, as its machine dies): within 90 s every client is
   linked again, none of them to n1, each of the two others holding at least 70% of a half; no
   client failed more than 8 tries in a row. Meanwhile, 13 more clients picked at random among
   those node 1 held, each opened as soon as the store says it is linked again: a frame each.

Every wait has a deadline. It prints `ok: …` lines, or `FAIL: …` and exits 1.
"""

from __future__ import annotations

import importlib.machinery
import importlib.util
import json
import os
import random
import shutil
import signal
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


C = load("salsa_cluster_check", HERE.parent / "sandbox/cluster.py")
Fail, run, wait_for, SALSA, SALSA_DEV = C.Fail, C.run, C.wait_for, C.SALSA, C.SALSA_DEV
N = int(os.environ.get("FLEET_CLIENTS") or 1500)
PICKS_BEFORE, PICKS_DURING = 7, 13


def spread(store: Path) -> dict[str, int]:
    return {node: int(n) for node, n in C.sql(store, "SELECT node, count(*) FROM client_links GROUP BY node")}


def desktop(port: int, target: str) -> None:
    p = run(SALSA_DEV, "probe", "desktop", "--url", f"wss://127.0.0.1:{port}/swp", "--insecure", "--target", target,
            "--hold-ms", "100", check=False, timeout=60)
    try:
        out = json.loads(p.stdout)
    except json.JSONDecodeError:
        raise Fail(f"{target}'s desktop through :{port}: the probe exited {p.returncode}: {p.stderr[-600:]}")
    if p.returncode != 0 or out.get("error") is not None or out.get("frames", 0) < 1:
        raise Fail(f"{target}'s desktop through :{port} ({p.returncode}): {json.dumps(out)[:300]} {p.stderr[-300:]}")


class Fleet:
    def __init__(self, w: Path, url: str, key: str):
        self.out, self.err = w / "fleet.out", w / "fleet.err"
        with open(self.out, "wb") as out, open(self.err, "wb") as err:
            self.proc = subprocess.Popen(
                [SALSA_DEV, "fleet", "--url", url, "--key", key, "--clients", str(N), "--every", "0.5",
                 "--enrol-at-once", "16"], stdout=out, stderr=err, stdin=subprocess.DEVNULL, start_new_session=True)

    def last(self) -> dict:
        if self.proc.poll() is not None:
            raise Fail(f"salsa-dev fleet exited {self.proc.returncode}: {self.err.read_text()[-600:]}")
        for line in reversed(self.out.read_text(errors="replace").splitlines()):
            try:
                return json.loads(line)
            except ValueError:
                continue
        return {}

    def stop(self) -> None:
        if self.proc.poll() is None:
            os.killpg(self.proc.pid, signal.SIGTERM)
            self.proc.wait(timeout=30)


def main() -> int:
    w = Path(tempfile.mkdtemp(prefix="clients-cluster-", dir=os.environ.get("GATE_TMP")))
    nodes: list = []
    fleet = None
    status = 1
    try:
        store = w / "shared/salsa.db"
        store.parent.mkdir()
        n1, n2, n3 = (C.Node(w, i, store, "") for i in (1, 2, 3))
        nodes += [n1, n2, n3]
        n1.start()
        n1.ready()
        for n in (n2, n3):
            n.start_args = ["--join", C.join_token(n1.state)]
            n.start()
        n2.ready()
        n3.ready()
        cluster = load("salsa_harness_cluster", C.ROOT / "tools/harness/cluster")
        front = cluster.Front(0, [n1.port, n2.port, n3.port])
        front_port = front.port
        threading.Thread(target=front.serve_forever, daemon=True).start()
        key = run(SALSA, "target", "key", "add", "fleet", "--offers", "desktop", "--cap", str(N), "--per-minute",
                  "10000", "--state-dir", str(n1.state)).stdout.splitlines()[0].strip()
        t = time.monotonic()
        fleet = Fleet(w, f"https://127.0.0.1:{front_port}", key)
        wait_for(300, f"{N} clients linked", lambda: fleet.last().get("linked") == N)
        wait_for(10, f"{N} links in the store", lambda: sum(spread(store).values()) == N)
        each = spread(store)
        if sorted(each) != ["n1", "n2", "n3"] or min(each.values()) < 0.7 * N / 3:
            raise Fail(f"the links aren't spread over the three nodes: {each}")
        print(f"ok: {N} clients linked through the front in {time.monotonic() - t:.1f} s, spread {each}")

        # 2. Desktops on clients picked at random, through the front and each node.
        rng = random.Random()
        names = [f"fleet-{i}" for i in range(1, N + 1)]
        ports = [front_port, n1.port, n2.port, n3.port]
        for i, name in enumerate(rng.sample(names, PICKS_BEFORE)):
            desktop(ports[i % len(ports)], name)
        print(f"ok: desktops on {PICKS_BEFORE} clients picked at random, through the front and each node")

        # 3. Node 1 killed: its links move to n2 and n3, spread; sessions on its clients meanwhile.
        held = [r[0] for r in C.sql(store, "SELECT target FROM client_links WHERE node = 'n1'")]
        picks = rng.sample(held, min(PICKS_DURING, len(held)))
        before = fleet.last()
        C.signal_node(n1, signal.SIGKILL)
        n1.proc.wait(timeout=20)
        killed = time.monotonic()
        alive = [front_port, n2.port, n3.port]
        for i, name in enumerate(picks):
            wait_for(90, f"{name} linked again to n2 or n3", lambda: C.sql(
                store, f"SELECT node FROM client_links WHERE target = '{name}' AND node != 'n1'"))
            desktop(alive[i % len(alive)], name)
        print(f"ok: desktops on {len(picks)} of node 1's clients, picked at random, as each was linked again")
        wait_for(90 - (time.monotonic() - killed), f"all {N} clients linked again",
                 lambda: fleet.last().get("linked") == N)
        relinked = time.monotonic() - killed
        # Node 1's rows are gone as its links come back elsewhere (one link for a target).
        wait_for(10, "every link on n2 and n3", lambda: sum(spread(store).get(n, 0) for n in ("n2", "n3")) == N)
        each = spread(store)
        if each.get("n1") or min(each.get("n2", 0), each.get("n3", 0)) < 0.7 * N / 2:
            raise Fail(f"node 1's links didn't move to the others spread: {each}")
        after = fleet.last()
        if after.get("worst_tries", 0) > 8:
            raise Fail(f"a client failed {after['worst_tries']} tries in a row: {json.dumps(after.get('errors'))[:600]}")
        print(f"ok: node 1 killed: all {N} clients linked again in {relinked:.1f} s, spread {each}; "
              f"at most {after.get('worst_tries')} failed tries in a row, "
              f"{after.get('tries_failed', 0) - before.get('tries_failed', 0)} in all")
        status = 0
    except Fail as e:
        print(f"FAIL: {e}")
        if fleet:
            try:
                print(json.dumps(fleet.last())[:1500])
            except Fail as f:
                print(f)
        for n in nodes:
            print(f"--- node {n.i}:\n{n.tail()}")
    finally:
        if fleet:
            fleet.stop()
        for n in nodes:
            if n.proc and n.proc.poll() is None:
                C.signal_node(n, signal.SIGKILL)
                n.proc.wait(timeout=20)
        if status == 0:
            shutil.rmtree(w, ignore_errors=True)
    return status


if __name__ == "__main__":
    sys.exit(main())
