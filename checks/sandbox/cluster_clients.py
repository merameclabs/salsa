#!/usr/bin/env python3
"""Clients, black-box: a Salsa client's link on any node of three. Three `salsa serve --dev`
on one SQLite store (`[store] path`), nodes 2 and 3 joined with tokens, the build's
`salsa-client` (`--vnc test-pattern`, `--ssh` the test sshd), a client target `box` and an ssh target
`box-sh` through it, and a front that sends each new connection to the next
node in turn, as `just dev-cluster`'s does.

1. Client A enrols at node 1 and links there (the store's `client_links` says n1). Through node 2:
   a person's desktop and terminal, and an agent's `observe` and `shell_run`; through the front,
   a person's desktop. Each stream is asked of node 1's link, and dialed back to node 1, which
   carries it to node 2 (or whichever node the front chose).
2. The admin API's `connected` is true on each node.
3. Enrolled again at node 2 (client B): A, linked to node 1, exits 3 within 5 s.
4. Client C, with B's enrolment, links to node 3: B exits 4 within 5 s, and the store says n3.
5. C stopped: `connected` is false on each node within 60 s.
6. Client D, with that enrolment and the front's URL, links to some node L. L killed: D links to
   another node within its backoff (5 s), and a desktop through a node that is up opens.
7. D's node stopped (SIGTERM): it asks D's link to move, and D links to the last node within 5 s,
   with no error.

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
Fail, run, wait_for, SALSA, SALSA_DEV = C.Fail, C.run, C.wait_for, C.SALSA, C.SALSA_DEV
CLIENT = os.environ.get("SALSA_CLIENT_BIN") or str(C.ROOT / "target/release/salsa-client")


def linked(store: Path) -> str | None:
    rows = C.sql(store, "SELECT node FROM client_links WHERE target = 'box'")
    return rows[0][0] if rows else None


def connected(node) -> bool | None:
    """The admin API's `connected` for box, through NODE (`--dev`: the dev user, an admin)."""
    request = urllib.request.Request(f"{node.url}/api/v1/admin/targets/box", headers={
        "Sec-Fetch-Site": "same-origin", "Origin": node.url})
    with urllib.request.urlopen(request, timeout=10, context=ssl._create_unverified_context()) as answer:
        return json.loads(answer.read())["client"]["connected"]


class Client:
    """A `salsa-client` process: enrol, or run with a saved enrolment."""

    def __init__(self, w: Path, name: str, args: list[str]):
        self.name, self.out, self.err = name, w / f"{name}.out", w / f"{name}.err"
        with open(self.out, "wb") as out, open(self.err, "wb") as err:
            self.proc = subprocess.Popen([CLIENT, *args], stdout=out, stderr=err, stdin=subprocess.DEVNULL,
                                         start_new_session=True)

    def links(self) -> int:
        return self.out.read_text(errors="replace").count("connected to")

    def wait_linked(self, count: int = 1, seconds: float = 15) -> None:
        def up():
            if self.proc.poll() is not None:
                raise Fail(f"client {self.name} exited {self.proc.returncode}: {self.tail()}")
            return self.links() >= count
        wait_for(seconds, f"client {self.name} linked", up)

    def exited(self, seconds: float) -> int:
        try:
            return self.proc.wait(timeout=seconds)
        except subprocess.TimeoutExpired:
            raise Fail(f"client {self.name} still runs {seconds:g} s on: {self.tail()}")

    def tail(self) -> str:
        return (self.out.read_text(errors="replace") + self.err.read_text(errors="replace"))[-800:]

    def stop(self) -> None:
        if self.proc.poll() is None:
            os.killpg(self.proc.pid, signal.SIGTERM)
            self.proc.wait(timeout=10)


def swp(port: int) -> str:
    return f"wss://127.0.0.1:{port}/swp"


def desktop(port: int, what: str) -> None:
    p = run(SALSA_DEV, "probe", "desktop", "--url", swp(port), "--insecure", "--target", "box", "--hold-ms", "100",
            check=False, timeout=60)
    try:
        out = json.loads(p.stdout)
    except json.JSONDecodeError:
        raise Fail(f"{what}: the desktop probe exited {p.returncode}: {p.stderr[-600:]}")
    if p.returncode != 0 or out.get("error") is not None or out.get("frames", 0) < 1:
        raise Fail(f"{what}: the desktop probe ({p.returncode}): {json.dumps(out)[:300]} {p.stderr[-300:]}")


def main() -> int:
    C.use_store(sys.argv[1:])
    if not os.access(CLIENT, os.X_OK):
        raise SystemExit(f"{CLIENT} is missing (the build.release check builds it)")
    w = Path(tempfile.mkdtemp(prefix="cluster-clients-", dir=os.environ.get("GATE_TMP")))
    started: list = []
    clients: list[Client] = []
    procs: list = []
    front = None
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
        started += [n1, n2, n3]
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
        front_url = f"https://127.0.0.1:{front_port}"

        def target(*args: str) -> str:
            return run(SALSA, "target", *args, "--state-dir", str(n1.state)).stdout

        target("add", "box", "--kind", "vnc", "--client")
        target("add", "box-sh", "--client-of", "box", "--user", info["user"], "--host-key", info["host_key_sha256"])
        pin = next(line.split("sha256=", 1)[1][:64] for line in n1.log.read_text().splitlines()
                   if "self-signed certificate sha256=" in line)

        def enrol(name: str, url: str) -> Client:
            code = target("code", "box").splitlines()[0]
            c = Client(w, name, ["enrol", url, code, "--pin", pin, "--vnc", "test-pattern", "--ssh",
                                 f"127.0.0.1:{info['port']}", "--config", str(w / f"{name}.json")])
            clients.append(c)
            c.wait_linked()
            return c

        # 1. A at node 1; sessions through node 2, and through the front.
        a = enrol("a", n1.url)
        wait_for(5, "A's link placed at n1", lambda: linked(store) == "n1")
        desktop(n2.port, "a person's desktop through node 2")
        p = run(SALSA_DEV, "probe", "term", "--url", swp(n2.port), "--insecure", "--target", "box-sh", "--cmd",
                'printf "X-%s\\n" DONE', "--dump-diffs", str(w / "term.diffs"), check=False, timeout=60)
        if p.returncode != 0 or "X-DONE" not in (w / "term.diffs").read_text(errors="replace"):
            raise Fail(f"a person's terminal on box-sh through node 2 ({p.returncode}): {p.stderr[-600:]}")
        observe = json.loads(run(SALSA_DEV, "mcp", "call", "--dev", "--state-dir", str(n2.state), "--insecure",
                                 "--open", "box", "observe", "{}", timeout=60).stdout)
        if observe.get("isError") or not any(c.get("type") == "image" for c in observe.get("content", [])):
            raise Fail(f"an agent's observe on box through node 2: {json.dumps(observe)[:400]}")
        shell = json.loads(run(SALSA_DEV, "mcp", "call", "--dev", "--state-dir", str(n2.state), "--insecure",
                               "--open", "box-sh", "shell_run", json.dumps({"cmd": "printf shell-%s ok"}),
                               timeout=60).stdout)
        if shell.get("isError") or "shell-ok" not in json.dumps(shell):
            raise Fail(f"an agent's shell_run on box-sh through node 2: {json.dumps(shell)[:400]}")
        desktop(front_port, "a person's desktop through the front")
        carried = sum(n.log.read_text(errors="replace").count("carrying a client's stream") for n in (n1, n2, n3))
        asked = n1.log.read_text(errors="replace").count("a client's stream asked by another node")
        if asked < 4 or carried < 4:
            raise Fail(f"node 1 was asked for {asked} streams and {carried} were carried, not 4 or more")
        print(f"ok: a client linked to node 1 opens desktops, terminals, observe and shell_run through node 2 "
              f"and the front ({asked} streams asked of node 1, {carried} carried)")

        # 2. Connected, whichever node answers.
        for n in (n1, n2, n3):
            if connected(n) is not True:
                raise Fail(f"node {n.i} says box's client isn't connected")
        print("ok: every node says box's client is connected")

        # 3. Enrolled again at node 2: A exits 3 within 5 s.
        t = time.monotonic()
        b = enrol("b", n2.url)
        code = a.exited(5)
        if code != 3:
            raise Fail(f"client A exited {code}, not 3, after box was enrolled again: {a.tail()}")
        wait_for(5, "B's link placed at n2", lambda: linked(store) == "n2")
        print(f"ok: box enrolled again at node 2: client A, linked to node 1, exited 3 in {time.monotonic() - t:.1f} s")

        # 4. C with B's enrolment links to node 3: B exits 4 within 5 s.
        saved = json.loads((w / "b.json").read_text())
        saved["url"] = n3.url
        (w / "c.json").write_text(json.dumps(saved))
        (w / "c.json").chmod(0o600)
        t = time.monotonic()
        c = Client(w, "c", ["run", "--config", str(w / "c.json")])
        clients.append(c)
        c.wait_linked()
        code = b.exited(5)
        if code != 4:
            raise Fail(f"client B exited {code}, not 4, when C linked with its enrolment: {b.tail()}")
        wait_for(5, "C's link placed at n3", lambda: linked(store) == "n3")
        print(f"ok: a second client of the enrolment linked to node 3 took the link: B exited 4 in "
              f"{time.monotonic() - t:.1f} s")

        # 5. C stopped: offline on every node within 60 s.
        t = time.monotonic()
        c.stop()
        wait_for(60, "every node says box's client is offline",
                 lambda: all(connected(n) is False for n in (n1, n2, n3)))
        print(f"ok: the client stopped: every node says offline in {time.monotonic() - t:.1f} s")

        # 6. D through the front; its node killed: it links to another within its backoff.
        saved["url"] = front_url
        (w / "d.json").write_text(json.dumps(saved))
        (w / "d.json").chmod(0o600)
        d = Client(w, "d", ["run", "--config", str(w / "d.json")])
        clients.append(d)
        d.wait_linked()
        wait_for(5, "D's link placed", lambda: linked(store) is not None)
        held = next(n for n in (n1, n2, n3) if f"n{n.i}" == linked(store))
        others = [n for n in (n1, n2, n3) if n is not held]
        desktop(others[0].port, f"a person's desktop through node {others[0].i}, D linked to node {held.i}")
        t = time.monotonic()
        held.kill()
        d.wait_linked(2, seconds=5)
        wait_for(5, "D's new link placed", lambda: linked(store) not in (None, f"n{held.i}"))
        print(f"ok: node {held.i}, which held D's link, killed: D linked to {linked(store)} in "
              f"{time.monotonic() - t:.1f} s")
        desktop(others[1].port, f"a person's desktop through node {others[1].i} after node {held.i} died")
        print(f"ok: the next desktop opens through node {others[1].i}")

        # 7. That node stopped (SIGTERM, as a drain ends): it asks D to move, and D links to the
        # last node with no error.
        moving, last = (others[1], others[0]) if linked(store) == f"n{others[1].i}" else (others[0], others[1])
        errors = d.err.read_text(errors="replace").count("no link to")
        t = time.monotonic()
        moving.kill(signal.SIGTERM)
        d.wait_linked(3, seconds=5)
        wait_for(5, "D's link placed at the last node", lambda: linked(store) == f"n{last.i}")
        if "asked this link to move" not in d.out.read_text(errors="replace"):
            raise Fail(f"D wasn't asked to move when node {moving.i} stopped: {d.tail()}")
        if d.err.read_text(errors="replace").count("no link to") != errors:
            raise Fail(f"D said it had no link when node {moving.i} stopped: {d.tail()}")
        print(f"ok: node {moving.i} stopped: D moved to node {last.i} in {time.monotonic() - t:.1f} s, with no error")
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
        if front:
            front.close()
        for n in started:
            n.kill(signal.SIGTERM)
        for p in procs:
            try:
                os.killpg(p.pid, signal.SIGTERM)
                p.wait(timeout=10)
            except Exception:
                pass
        if status == 0:
            shutil.rmtree(w, ignore_errors=True)
    return status


if __name__ == "__main__":
    sys.exit(main())
