#!/usr/bin/env python3
"""Draining a node, black-box: a node drained and stopped for an upgrade, with no session cut. Three
`salsa serve --dev` on one store (nodes 2 and 3 joined), the build's `salsa-client` with a test
sshd (`box-sh`, a shell through the client target `box`), its URL a proxy of the check's own whose
next connections go where the check says (a load balancer's view of the nodes).

1. The client links to node 2. A terminal at node 1 (its stream asked of node 2's link and carried
   through node 2), and one at node 2, each running `sleep`.
2. The proxy sends new connections to node 3, and node 2 is drained through node 3's API: node 2's
   `/readyz` says 503 within 4 s; `salsa node list` says it is draining and what holds it.
3. The stream node 2 carried moves (node 1 takes its continuation), and once node 2's own terminal
   ends, the client's link moves to node 3 (within its backoff). Node 2 is `drained`, and agents'
   sessions opened through node 2's own URL open on node 1 or 3 (once the link has moved: an open
   while the client links again finds it away, as after a node's stop). Stopped
   (SIGTERM), node 1's terminal goes on to its end, its output whole.
4. Node 2 started again stays drained (503), and the harness's `cluster listed` (what `just
   dev-restart --node` waits for) says it runs. The last node serving isn't drained without
   `--last`. Undrained, node 2 serves: `/readyz` 200, and an agent's session opened through it is
   its own.

Every wait has a deadline. It prints `ok: …` lines, or `FAIL: …` and exits 1.
"""

from __future__ import annotations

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
import urllib.error
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent


def load(name: str, path: Path):
    """The module at PATH, loaded once by NAME: a check that loads this one shares its cluster.py,
    whose state (the store `--postgres` chose) the two read."""
    if name in sys.modules:
        return sys.modules[name]
    loader = importlib.machinery.SourceFileLoader(name, str(path))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    loader.exec_module(module)
    return module


C = load("salsa_cluster_check", HERE / "cluster.py")
CC = load("salsa_cluster_clients_check", HERE / "cluster_clients.py")
Fail, run, wait_for, SALSA, SALSA_DEV = C.Fail, C.run, C.wait_for, C.SALSA, C.SALSA_DEV
CONTEXT = ssl._create_unverified_context()


def ready(node) -> int:
    """NODE's `GET /readyz` status."""
    try:
        with urllib.request.urlopen(f"{node.url}/readyz", timeout=5, context=CONTEXT) as answer:
            return answer.status
    except urllib.error.HTTPError as e:
        return e.code


def post(node, path: str, body: dict) -> tuple[int, dict]:
    """POST PATH of NODE's API as `--dev`'s browser (an admin): the status and the answer's JSON."""
    request = urllib.request.Request(f"{node.url}/api/v1{path}", data=json.dumps(body).encode(), method="POST",
                                     headers={"Sec-Fetch-Site": "same-origin", "Origin": node.url,
                                              "Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(request, timeout=10, context=CONTEXT) as answer:
            return answer.status, json.loads(answer.read())
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read() or b"{}")


def term(port: int, cmd: str, out: Path) -> subprocess.Popen:
    """A person's terminal on box-sh at the node on PORT, running CMD until it prints its sentinel
    (`X-DONE`): its probe, in the background."""
    script = out.with_suffix(".script")
    script.write_text("\n".join(json.dumps(step) for step in [
        {"type": f"{cmd}\r"}, {"wait": "X-DONE", "timeout_ms": 40000}]) + "\n")
    return subprocess.Popen([SALSA_DEV, "probe", "term", "--url", CC.swp(port), "--insecure", "--target", "box-sh",
                             "--script", str(script), "--out", str(out.with_suffix(".out")), "--dump-diffs", str(out)],
                            stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, stdin=subprocess.DEVNULL, text=True,
                            start_new_session=True)


def finished(probe: subprocess.Popen, out: Path, what: str, seconds: float) -> None:
    try:
        probe.wait(timeout=seconds)
    except subprocess.TimeoutExpired:
        raise Fail(f"{what}: still running {seconds:g} s on")
    shown = out.read_text(errors="replace") if out.exists() else ""
    if probe.returncode != 0 or "X-DONE" not in shown:
        raise Fail(f"{what}: the probe exited {probe.returncode} without its sentinel: {probe.stderr.read()[-600:]}")


def agent_open(node, key: str) -> str:
    """An agent's session on box-sh opened through NODE's own URL (`--dev`'s agent there): the node
    that holds it, as the store says."""
    p = run(SALSA_DEV, "mcp", "call", "--dev", "--state-dir", str(node.state), "--insecure", "--open", "box-sh",
            "--open-key", key, "shell_run", json.dumps({"cmd": "printf open-%s ok"}), timeout=90)
    if "open-ok" not in p.stdout:
        raise Fail(f"an agent's shell_run through node {node.i}: {p.stdout[-400:]} {p.stderr[-400:]}")
    handle = next((l.split(": ", 1)[1].split(" ")[0] for l in p.stderr.splitlines() if l.startswith("session_open")), "")
    rows = C.sql(node.store, f"SELECT node FROM agent_nodes WHERE handle = '{handle}'")
    if not rows:
        raise Fail(f"the agent's session {handle!r} opened through node {node.i} is on no node: {p.stderr[-400:]}")
    return rows[0][0]


def main() -> int:
    C.use_store(sys.argv[1:])
    if not os.access(CC.CLIENT, os.X_OK):
        raise SystemExit(f"{CC.CLIENT} is missing (the build.release check builds it)")
    w = Path(tempfile.mkdtemp(prefix="cluster-drain-", dir=os.environ.get("GATE_TMP")))
    started: list = []
    clients: list = []
    procs: list = []
    proxy = None
    status = 1
    try:
        store = w / "shared/salsa.db"
        store.parent.mkdir()
        first = w / "node1"
        first.mkdir(mode=0o700)
        ca = run(SALSA, "ca", "show", "--state-dir", str(first)).stdout
        (w / "user-ca.pub").write_text(ca)
        sshd = subprocess.Popen([SALSA_DEV, "testenv", "sshd", "--json", "--user-ca", str(w / "user-ca.pub"),
                                 "--target", "box-sh"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                stdin=subprocess.DEVNULL, text=True, start_new_session=True)
        procs.append(sshd)
        info = json.loads(sshd.stdout.readline())
        n1, n2, n3 = (C.Node(w, i, store, "") for i in (1, 2, 3))
        for n in (n1, n2, n3):
            n.store = store
        started += [n1, n2, n3]
        n1.start()
        n1.ready()
        for n in (n2, n3):
            n.start_args = ["--join", C.join_token(n1.state)]
            n.start()
        n2.ready()
        n3.ready()
        # The client's URL: a proxy whose next connections go where `proxy.to` says.
        cluster = load("salsa_harness_cluster", C.ROOT / "tools/harness/cluster")
        proxy = cluster.Front(0, [n2.port])
        threading.Thread(target=proxy.serve_forever, daemon=True).start()

        def target(*args: str) -> str:
            return run(SALSA, "target", *args, "--state-dir", str(n1.state)).stdout

        target("add", "box", "--kind", "vnc", "--client")
        target("add", "box-sh", "--client-of", "box", "--user", info["user"], "--host-key", info["host_key_sha256"])
        pin = next(line.split("sha256=", 1)[1][:64] for line in n1.log.read_text().splitlines()
                   if "self-signed certificate sha256=" in line)
        code = target("code", "box").splitlines()[0]
        client = CC.Client(w, "a", ["enrol", f"https://127.0.0.1:{proxy.port}", code, "--pin", pin, "--vnc",
                                    "test-pattern", "--ssh", f"127.0.0.1:{info['port']}", "--config",
                                    str(w / "a.json")])
        clients.append(client)
        client.wait_linked()
        wait_for(5, "the client's link at node 2", lambda: CC.linked(store) == "n2")

        # 1. A terminal at node 1, its stream carried through node 2; one at node 2.
        carried_out, own_out = w / "carried.diffs", w / "own.diffs"
        carried = term(n1.port, 'sleep 9; printf "X-%s\\n" DONE', carried_out)
        procs.append(carried)
        wait_for(20, "node 2 carrying node 1's terminal's stream",
                 lambda: "carrying a client's stream to its session's node" in n2.log.read_text(errors="replace"))
        own = term(n2.port, 'sleep 3; printf "X-%s\\n" DONE', own_out)
        procs.append(own)
        wait_for(20, "node 2's own terminal open", lambda: C.nodes(n1.state)["n2"]["sessions"] >= 1)
        print("ok: the client linked to node 2; a terminal at node 1 through node 2's carry, and one at node 2")

        # 2. Drained through node 3's API, the proxy now sending new connections to node 3.
        proxy.to = [n3.port]
        t = time.monotonic()
        status_code, answer = post(n3, "/admin/nodes/n2/drain", {})
        if status_code != 200 or answer.get("draining") is not True:
            raise Fail(f"draining node 2 through node 3 answered {status_code}: {answer}")
        wait_for(4, "node 2's /readyz saying 503", lambda: ready(n2) == 503)
        listed = C.nodes(n1.state)["n2"]
        if listed["state"] not in ("draining", "drained") or listed["drained_by"] in (None, ""):
            raise Fail(f"salsa node list says node 2 is {listed}")
        print(f"ok: node 2 drained through node 3: /readyz 503 in {time.monotonic() - t:.1f} s, listed "
              f"{listed['state']} ({', '.join(listed['holding']) or 'nothing'})")
        # 3. The carried stream moves; node 2's own terminal ends, and the link moves to node 3.
        wait_for(10, "node 1 taking the carried stream's continuation",
                 lambda: "a client's stream dialed again" in n1.log.read_text(errors="replace"))
        finished(own, own_out, "node 2's own terminal, drained", 20)
        wait_for(10, "the client's link at node 3", lambda: CC.linked(store) == "n3")
        wait_for(10, "node 2 drained", lambda: C.nodes(n1.state)["n2"]["state"] == "drained")
        print(f"ok: node 1's stream moved off node 2, node 2's terminal ended whole, the link moved to node 3, "
              f"and node 2 is drained {time.monotonic() - t:.1f} s after the drain")
        on = [agent_open(n2, f"drain-check-{k}") for k in range(2)]
        if "n2" in on:
            raise Fail(f"an agent's session opened through drained node 2 is on it: {on}")
        print(f"ok: agents' sessions opened through node 2's own URL opened on {', '.join(on)}")
        n2.kill(signal.SIGTERM)
        finished(carried, carried_out, "node 1's terminal, after node 2 stopped", 20)
        print("ok: node 2 stopped: node 1's terminal, whose stream node 2 carried, went on to its end")

        # 4. Started again (an upgrade), it stays drained until undrained.
        n2.start()
        n2.ready()
        wait_for(6, "node 2 restarted, still drained", lambda: ready(n2) == 503)
        # What `just dev-restart --node 2` waits for (the harness's `cluster listed`): a node started
        # again drained is listed running, and the states it reads are the API's.
        states = json.loads((C.ROOT / "api/openapi.json").read_text())["components"]["schemas"]["AdminNode"][
            "properties"]["state"]["enum"]
        if sorted(states) != sorted([*cluster.LIVE_STATES, "gone"]):
            raise Fail(f"tools/harness/cluster's LIVE_STATES {cluster.LIVE_STATES} aren't the API's states {states} "
                       "but gone")
        wait_for(6, "node 2, started again drained, listed running (what just dev-restart --node waits for)",
                 lambda: cluster.listed(n1.state, "n2", SALSA))
        run(SALSA, "node", "drain", "n1", "--state-dir", str(n1.state))
        last = run(SALSA, "node", "drain", "n3", "--state-dir", str(n1.state), check=False)
        if last.returncode != 1 or "last node serving" not in last.stderr:
            raise Fail(f"draining the last node serving wasn't refused: {last.returncode} {last.stderr}")
        run(SALSA, "node", "undrain", "n1", "--state-dir", str(n1.state))
        run(SALSA, "node", "undrain", "n2", "--state-dir", str(n1.state))
        wait_for(6, "node 2 serving again", lambda: ready(n2) == 200)
        if C.nodes(n1.state)["n2"]["state"] != "serving":
            raise Fail(f"node 2 undrained is listed {C.nodes(n1.state)['n2']}")
        where = agent_open(n2, "drain-check-after")
        if where != "n2":
            raise Fail(f"an agent's session through node 2, undrained, opened on {where}")
        print("ok: node 2 started again stayed drained; the last node serving needs --last; undrained, it "
              "serves its own sessions")
        status = 0
    except Fail as e:
        print(f"FAIL: {e}")
        for n in started:
            print(f"--- node {n.i}'s log:\n{n.tail()}")
        for c in clients:
            print(f"--- client {c.name}:\n{c.tail()}")
    finally:
        for c in clients:
            try:
                c.stop()
            except Exception:
                pass
        if proxy:
            proxy.close()
        for n in started:
            n.kill(signal.SIGTERM)
        for p in procs:
            try:
                if p.poll() is None:
                    os.killpg(p.pid, signal.SIGTERM)
                p.wait(timeout=10)
            except Exception:
                pass
        if status == 0:
            shutil.rmtree(w, ignore_errors=True)
    return status


if __name__ == "__main__":
    sys.exit(main())
