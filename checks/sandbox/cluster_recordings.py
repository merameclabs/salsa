#!/usr/bin/env python3
"""Recordings, black-box: a recording made on one node plays, verifies and exports from
any. Two `salsa serve --dev` on one SQLite store (`[store] path`), node 2 joined with a token,
a test sshd (`dev-ssh`) and a test VNC desktop (`dev-vnc`), `[embed]` listing dev.
With `--postgres` (under `tools/pg-scratch run`) the store is a Postgres database: cluster.py's
`use_store`.

1. An agent's terminal and desktop, opened and closed through node 1: their recordings are in node
   1's spool alone.
2. Node 2 reads each as node 1 does, carried to node 1 over the relay: its verification (anchored
   by node 1's anchors), a terminal's cast, a desktop's records, and a range of its video, the
   same bytes.
3. `salsa recording verify` (text and JSON) and `export` (cast, JSONL, MP4) given node 2's state
   directory print what they print given node 1's, byte for byte: node 2's CLI reads the file and
   node 1's anchor log over a link of its own (`POST /cluster/recording`).
4. A playback grant made at node 2 reads node 1's recording's records from another origin, through
   node 2: 200, `Access-Control-Allow-Origin` naming it once, and node 1's bytes.
5. `POST /cluster/recording` on a connection no node's hello proved is refused 403 `not_a_node`.
6. Node 1 killed (every process at once, as its machine's death): node 2 answers the recording 503
   `target_unavailable` naming node n1, which is away, and its CLI's verify fails naming it. Node 1
   started again: node 2 reads it again.
7. Node 1 stopped (SIGTERM to `salsa serve` alone) with an agent's terminal and desktop open and a
   person's (SWP, held in `salsa-dev probe`): node 2 lists all four ended, with their sizes, at
   once. Its state directory deleted and `salsa node remove n1` run: node 2's list (the API's and
   `salsa recording list`'s) has its six recordings `removed`, the four with their sizes; the API
   answers one 404 `not_found` saying it was on node n1, which was removed, and the CLI's verify
   says so.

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

ORIGIN = "https://embedder.example"


def request(node, method: str, path: str, body: bytes | None = None,
            headers: dict | None = None) -> tuple[int, http.client.HTTPMessage, bytes]:
    """METHOD PATH at NODE, as `--dev`'s browser unless HEADERS say otherwise."""
    conn = http.client.HTTPSConnection("127.0.0.1", node.port, timeout=60,
                                       context=ssl._create_unverified_context())
    sent = {"Sec-Fetch-Site": "same-origin", "Origin": node.url}
    sent.update(headers or {})
    try:
        conn.request(method, path, body=body, headers={k: v for k, v in sent.items() if v is not None})
        answer = conn.getresponse()
        return answer.status, answer.headers, answer.read()
    finally:
        conn.close()


def mcp(node, target: str, tool: str, args: dict) -> tuple[str, dict]:
    """An agent's TOOL on TARGET through NODE (`salsa-dev mcp call --open`): (handle, result)."""
    p = run(SALSA_DEV, "mcp", "call", "--dev", "--state-dir", str(node.state), "--insecure", "--open", target,
            tool, json.dumps(args), timeout=90)
    handle = next((l.split(": ", 1)[1].split(" ")[0] for l in p.stderr.splitlines() if l.startswith("session_open")), "")
    result = json.loads(p.stdout)
    if result.get("isError"):
        raise Fail(f"{tool} on {target} through node {node.i}: {p.stdout[-600:]}")
    return handle, result


def close(node, handle: str) -> None:
    p = run(SALSA_DEV, "mcp", "call", "--dev", "--state-dir", str(node.state), "--insecure", "session_close",
            json.dumps({"handle": handle}), timeout=60)
    if json.loads(p.stdout).get("isError"):
        raise Fail(f"session_close {handle}: {p.stdout[-400:]}")


def cli(state: Path, *args: str, check: bool = True) -> subprocess.CompletedProcess:
    p = subprocess.run([SALSA, "recording", *args, "--state-dir", str(state)], capture_output=True, timeout=120)
    if check and p.returncode != 0:
        raise Fail(f"salsa recording {' '.join(args)} --state-dir {state.name} exited {p.returncode}: "
                   f"{p.stderr[-600:]!r}")
    return p


def main() -> int:
    C.use_store(sys.argv[1:])
    w = Path(tempfile.mkdtemp(prefix="cluster-recordings-", dir=os.environ.get("GATE_TMP")))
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
        vnc = subprocess.Popen([SALSA_DEV, "testenv", "vnc", "--json", "--size", "640x480"],
                               stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL,
                               text=True, start_new_session=True)
        procs.append(vnc)
        info = json.loads(sshd.stdout.readline())
        desk = json.loads(vnc.stdout.readline())
        target = ("[[target]]\nname = \"dev-ssh\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\n"
                  f"port = {info['port']}\nuser = {json.dumps(info['user'])}\n"
                  f"host_key_sha256 = {json.dumps(info['host_key_sha256'])}\n"
                  f"\n[[target]]\nname = \"dev-vnc\"\nkind = \"vnc\"\nhost = \"127.0.0.1\"\n"
                  f"port = {desk['port']}\n")
        embed = f"\n[embed]\norigins = [\"{ORIGIN}\"]\nprincipals = [\"dev\"]\n"
        n1, n2 = C.Node(w, 1, store, target, embed), C.Node(w, 2, store, target, embed)
        started += [n1, n2]
        n1.start()
        n1.ready()
        n2.start_args = ["--join", C.join_token(n1.state)]
        n2.start()
        n2.ready()

        # 1. A terminal's and a desktop's recordings, made through node 1.
        th, _ = mcp(n1, "dev-ssh", "shell_run", {"cmd": "seq 1 40; printf 'X-%s\\n' DONE"})
        dh, _ = mcp(n1, "dev-vnc", "observe", {})
        close(n1, th)
        close(n1, dh)
        entries = C.audit(n1.state)
        term, desktop = C.session_of(entries, th), C.session_of(entries, dh)
        spool = lambda node, rid: node.state / "spool" / f"{rid}.rec"
        if not spool(n1, term).exists() or spool(n2, term).exists() or spool(n2, desktop).exists():
            raise Fail("the recordings aren't in node 1's spool alone")

        def ended() -> bool:
            code, _, body = request(n2, "GET", "/api/v1/recordings?limit=10")
            states = {i["id"]: i["state"] for i in json.loads(body).get("items", [])} if code == 200 else {}
            return states.get(term) == "complete" and states.get(desktop) == "complete"
        wait_for(30, "node 2's list has both recordings complete", ended)

        def anchored() -> bool:
            for rid in (term, desktop):
                code, _, body = request(n1, "GET", f"/api/v1/recordings/{rid}")
                v = json.loads(body).get("verification") or {} if code == 200 else {}
                if not v.get("anchor") or v.get("anchored_segments") != v.get("segments"):
                    return False
            return True
        # Node 1 anchors every 5 s: what node 2 reads is then what node 1 reads, anchors and all.
        wait_for(30, "node 1 anchored both recordings whole", anchored)
        print(f"ok: a terminal's ({term}) and a desktop's ({desktop}) recordings made through node 1, in its spool alone")

        # 2. Node 2 reads them as node 1 does.
        for rid in (term, desktop):
            c1, _, b1 = request(n1, "GET", f"/api/v1/recordings/{rid}")
            c2, _, b2 = request(n2, "GET", f"/api/v1/recordings/{rid}")
            v1, v2 = json.loads(b1), json.loads(b2)
            if c1 != 200 or c2 != 200 or v1 != v2 or not v2["verification"]["ok"] or not v2["verification"]["anchor"]:
                raise Fail(f"{rid} at node 1 ({c1}) and node 2 ({c2}): {b1[:400]!r} / {b2[:400]!r}")
        reads = [(f"{term}/cast", {}), (f"{desktop}/records", {}),
                 (f"{desktop}/video?playback=check", {"Range": "bytes=0-199"})]
        for path, extra in reads:
            c1, _, b1 = request(n1, "GET", f"/api/v1/recordings/{path}", headers=extra)
            c2, _, b2 = request(n2, "GET", f"/api/v1/recordings/{path}", headers=extra)
            if c1 not in (200, 206) or c2 != c1 or b1 != b2 or not b1:
                raise Fail(f"{path} at node 1 ({c1}, {len(b1)} bytes) and node 2 ({c2}, {len(b2)} bytes) differ")
        print("ok: node 2 reads node 1's recordings as node 1 does: verified and anchored, the terminal's cast, "
              "the desktop's records and its video's first 200 bytes, the same bytes")

        # 3. The CLI given node 2's state directory, byte for byte.
        runs = [("verify", term), ("verify", desktop, "--json"), ("export", term),
                ("export", term, "--format", "jsonl"), ("export", desktop, "--format", "mp4")]
        for args in runs:
            o1, o2 = cli(n1.state, *args).stdout, cli(n2.state, *args).stdout
            if o1 != o2 or not o1:
                raise Fail(f"salsa recording {' '.join(args)}: node 1's {len(o1)} bytes, node 2's {len(o2)}: "
                           f"{o1[:200]!r} / {o2[:200]!r}")
        print("ok: salsa recording verify (text, JSON) and export (cast, JSONL, MP4) given node 2's state "
              "directory print node 1's, byte for byte")

        # 4. A playback grant made at node 2, from another origin.
        # As node 2's dev agent, the embedder's backend: an agent's call, with its token and proof.
        url = f"{n2.url}/api/v1/embed/playback"
        p = run(SALSA_DEV, "agent", "headers", "--agent-file", str(n2.state / "dev-agent.json"), "--insecure",
                "--method", "POST", "--url", url)
        agent = {"Origin": None, "Sec-Fetch-Site": None, "Content-Type": "application/json"}
        for line in p.stdout.splitlines():
            name, colon, value = line.partition(":")
            if colon:
                agent[name.strip()] = value.strip()
        code, _, body = request(n2, "POST", "/api/v1/embed/playback", json.dumps({"recording": desktop}).encode(),
                                agent)
        if code != 200:
            raise Fail(f"a playback grant at node 2 for node 1's recording: {code} {body[:300]!r}")
        grant = json.loads(body)["grant"]
        _, _, want = request(n1, "GET", f"/api/v1/recordings/{desktop}/records")
        code, headers, got = request(n2, "GET", f"/api/v1/recordings/{desktop}/records", headers={
            "Origin": ORIGIN, "Sec-Fetch-Site": "cross-site", "Authorization": f"Playback {grant}"})
        allowed = headers.get_all("Access-Control-Allow-Origin") or []
        vary = [v.strip() for h in headers.get_all("Vary") or [] for v in h.split(",")]
        if code != 200 or allowed != [ORIGIN] or vary.count("Origin") != 1 or got != want:
            raise Fail(f"records by a grant from {ORIGIN} through node 2: {code}, allowed {allowed}, vary {vary}, "
                       f"{len(got)} bytes of {len(want)}: {got[:200]!r}")
        print(f"ok: a playback grant made at node 2 reads node 1's desktop recording from {ORIGIN}, "
              "allowed once, node 1's bytes")

        # 5. No node's hello.
        code, _, body = request(n1, "POST", "/cluster/recording",
                                json.dumps({"recording": desktop, "part": "file"}).encode(),
                                {"Content-Type": "application/json", "Origin": None, "Sec-Fetch-Site": None})
        if code != 403 or json.loads(body).get("error") != "not_a_node":
            raise Fail(f"POST /cluster/recording with no node's hello: {code} {body[:300]!r}")
        print("ok: POST /cluster/recording on a connection no node's hello proved is refused 403 not_a_node")

        # 6. Node 1 away, and back.
        C.signal_node(n1, signal.SIGKILL)
        n1.proc.wait(timeout=20)
        code, _, body = request(n2, "GET", f"/api/v1/recordings/{desktop}")
        problem = json.loads(body)
        if code != 503 or problem.get("code") != "target_unavailable" \
                or "on node n1, which is away" not in problem.get("detail", ""):
            raise Fail(f"node 1's recording at node 2 with node 1 away: {code} {body[:400]!r}")
        p = cli(n2.state, "verify", desktop, check=False)
        if p.returncode != 1 or b"n1 is away" not in p.stderr:
            raise Fail(f"salsa recording verify at node 2 with node 1 away: exit {p.returncode}, {p.stderr[-400:]!r}")
        n1.start()
        n1.ready()

        def back() -> bool:
            code, _, body = request(n2, "GET", f"/api/v1/recordings/{desktop}")
            return code == 200 and json.loads(body)["verification"]["ok"]
        wait_for(30, "node 2 reads node 1's recording again once node 1 is back", back)
        print("ok: with node 1 away, node 2 says the recording is on node n1, which is away (and its CLI says so); "
              "with node 1 back, node 2 reads it again")

        # 7. Node 1 stopped (SIGTERM, as `docker compose stop`) with terminals and desktops open,
        # its state directory gone with it (a container's volume removed), and removed: its
        # recordings say so at node 2, not away and not live.
        # An agent's sessions, and a person's (SWP) held open in the probes.
        th2, _ = mcp(n1, "dev-ssh", "shell_run", {"cmd": "seq 1 30"})
        dh2, _ = mcp(n1, "dev-vnc", "observe", {})
        entries = C.audit(n1.state)
        agents = [C.session_of(entries, th2), C.session_of(entries, dh2)]
        swp = f"wss://127.0.0.1:{n1.port}/swp"
        held = w / "held-desktop.session"
        for args in (["term", "--target", "dev-ssh", "--open-then-close"],
                     ["desktop", "--target", "dev-vnc", "--session-file", str(held)]):
            procs.append(subprocess.Popen([SALSA_DEV, "probe", *args, "--url", swp, "--insecure",
                                           "--hold-ms", "300000"], stdout=subprocess.DEVNULL,
                                          stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL,
                                          start_new_session=True))

        def listed() -> dict:
            code, _, body = request(n2, "GET", "/api/v1/recordings?limit=20")
            return {i["id"]: i for i in json.loads(body).get("items", [])} if code == 200 else {}

        def people() -> list:
            live = [i for rid, i in listed().items() if i["state"] == "live" and rid not in agents]
            return sorted(live, key=lambda i: i["kind"]) if len(live) == 2 and held.exists() else []
        wait_for(30, "node 2's list has a person's terminal and desktop live beside the agent's",
                 lambda: [i["kind"] for i in people()] == ["desktop", "terminal"])
        opened = [*agents, *(i["id"] for i in people())]
        if not all(spool(n1, rid).exists() for rid in opened):
            raise Fail(f"the open sessions' recordings aren't all in node 1's spool: {opened}")
        wait_for(30, "node 2's list has the open sessions' recordings live",
                 lambda: all(listed().get(rid, {}).get("state") == "live" for rid in opened))
        every = [term, desktop, *opened]
        n1.kill(signal.SIGTERM)
        # What node 1 wrote of them as it stopped is all there will be: nothing writes them later.
        items = listed()
        if any(items.get(rid, {}).get("state") not in ("complete", "incomplete") or not items[rid]["bytes"]
               for rid in opened):
            raise Fail(f"node 2's list once node 1 stopped: {json.dumps([items.get(r) for r in opened])}")
        shutil.rmtree(n1.state)
        run(SALSA, "node", "remove", "n1", "--state-dir", str(n2.state))
        items = listed()
        if any(items.get(rid, {}).get("state") != "removed" for rid in every) \
                or any(not items[rid]["bytes"] or not items[rid]["duration_ms"] for rid in opened):
            raise Fail(f"node 2's list after node 1's removal: {json.dumps([items.get(r) for r in every])}")
        code, _, body = request(n2, "GET", f"/api/v1/recordings/{desktop}")
        problem = json.loads(body)
        if code != 404 or problem.get("code") != "not_found" \
                or "was on node n1, which was removed" not in problem.get("detail", ""):
            raise Fail(f"a removed node's recording at node 2: {code} {body[:400]!r}")
        out = json.loads(cli(n2.state, "list", "--json").stdout)
        states = {r["id"]: r for r in out["recordings"]}
        if any(states.get(rid, {}).get("state") != "removed" for rid in every) \
                or any(not states[rid]["bytes"] for rid in opened):
            raise Fail(f"salsa recording list at node 2 after node 1's removal: {out}")
        p = cli(n2.state, "verify", desktop, check=False)
        if p.returncode != 1 or b"was on node n1, which was removed" not in p.stderr:
            raise Fail(f"salsa recording verify at node 2 after node 1's removal: exit {p.returncode}, "
                       f"{p.stderr[-400:]!r}")
        print("ok: node 1 stopped with an agent's and a person's terminal and desktop open, then removed: node 2's "
              "list (API and CLI) has its six recordings removed, the four it closed at its stop with their sizes, "
              "and node 2 "
              "answers one 404 saying it was on node n1, which was removed (and its CLI's verify says so)")
        status = 0
    except Fail as e:
        print(f"FAIL: {e}")
        for n in started:
            print(f"--- node {n.i}'s log ---\n{n.tail()}")
    finally:
        for n in started:
            n.kill()
        for p in procs:
            try:
                os.killpg(p.pid, signal.SIGTERM)
                p.wait(timeout=10)
            except (ProcessLookupError, subprocess.TimeoutExpired):
                pass
        if status == 0:
            shutil.rmtree(w, ignore_errors=True)
    return status


if __name__ == "__main__":
    sys.exit(main())
