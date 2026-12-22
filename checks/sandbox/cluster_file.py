#!/usr/bin/env python3
"""An instance file, black-box: nodes start from the instance's file, with nothing typed, as
containers or an autoscaler's machines are started. `salsa node file --new` makes the file with no
node and no store; `salsa serve --instance-file FILE` starts a node on a new state directory from
it.

1. Three `salsa serve` started at the same moment, on empty state directories and an empty store,
   each given the same file, make one instance: one says it made it and two that they joined;
   `salsa node list` shows three up; `salsa ca show` prints the same key on each, and each serves
   the same certificate; a VNC target's password saved through node 1 opens that target through
   node 2.
2. Refused, with the reason, before the state directory holds anything: a file from another
   instance (on a new state directory, and on a node's that holds this instance's keys, naming
   both), a damaged file, and a file the node can't read.
3. A fourth node started later from the file joins. `salsa node file` on node 1 changes the file:
   a new node given the old one is refused, saying it was replaced, and one given the new one with
   another store, which holds no instance, is refused rather than make a second instance. Node 4 stopped, its state
   directory deleted and started again from the new file joins as a new node: the old one shows
   `gone`, and `salsa node remove` takes it out.
4. The file's secret and the instance's keys are in none of: the store's bytes, the nodes' logs,
   and each node process's `cmdline` and `environ`.

With `--postgres` (under `tools/pg-scratch run`) the store is a Postgres database: cluster.py's
`use_store`.

Every wait has a deadline. It prints `ok: …` lines, or `FAIL: …` and exits 1.
"""

from __future__ import annotations

import base64
import importlib.machinery
import importlib.util
import json
import os
import secrets
import shutil
import signal
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent


def load(name: str, file: str):
    loader = importlib.machinery.SourceFileLoader(name, str(HERE / file))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


C = load("salsa_cluster_check", "cluster.py")
J = load("salsa_cluster_join_check", "cluster_join.py")
Fail, run, wait_for, SALSA, SALSA_DEV = C.Fail, C.run, C.wait_for, C.SALSA, C.SALSA_DEV
A = C.agent_run_module()


def said(node) -> str:
    """What NODE's last start wrote to its log."""
    with open(node.log, "rb") as log:
        log.seek(node.since)
        return log.read().decode(errors="replace")


def store_bytes(store: Path) -> bytes:
    """The store's bytes: the SQLite file and its WAL, or every Postgres table's rows as `COPY …
    (FORMAT binary)` writes them."""
    if C.POSTGRES:
        held = b""
        for (table,) in C.sql(store, "SELECT tablename FROM pg_tables WHERE schemaname = 'public'"):
            held += subprocess.run(["psql", C.POSTGRES, "-X", "-q", "-c", f'COPY "{table}" TO STDOUT (FORMAT binary)'],
                                   capture_output=True, check=True, timeout=60).stdout
        return held
    return b"".join(f.read_bytes() for f in store.parent.iterdir() if f.name.startswith("salsa.db"))


def main() -> int:
    C.use_store(sys.argv[1:])
    w = Path(tempfile.mkdtemp(prefix="cluster-file-", dir=os.environ.get("GATE_TMP")))
    procs: list = []
    started: list = []
    status = 1
    try:
        store = w / "shared/salsa.db"
        store.parent.mkdir()
        pw = secrets.token_hex(4)
        (w / "vnc-password").write_text(pw + "\n")
        os.chmod(w / "vnc-password", 0o600)
        vnc = subprocess.Popen([SALSA_DEV, "testenv", "vnc", "--json", "--server", "tigervnc", "--password-file",
                                str(w / "vnc-password")], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                               stdin=subprocess.DEVNULL, text=True, start_new_session=True)
        procs.append(vnc)
        target = ""

        # The instance's file, made with no node and no store.
        file = w / "instance"
        out = run(SALSA, "node", "file", str(file), "--new").stdout
        if (file.stat().st_mode & 0o777) != 0o600 or "a new instance's file" not in out:
            raise Fail(f"salsa node file --new: mode {oct(file.stat().st_mode)}: {out}")
        again = run(SALSA, "node", "file", str(file), "--new", check=False)
        if again.returncode == 0 or "is there already" not in again.stderr:
            raise Fail(f"salsa node file over a file: exit {again.returncode}: {again.stderr}")
        other = w / "other-instance"
        run(SALSA, "node", "file", str(other), "--new")

        line = vnc.stdout.readline() if vnc.stdout else ""
        if not line.startswith("{"):
            raise Fail(f"salsa-dev testenv vnc didn't start: {line!r}")
        info = json.loads(line)
        target = ("[[target]]\nname = \"dev-vnc\"\nkind = \"vnc\"\nhost = \"127.0.0.1\"\n"
                  f"port = {info['port']}\npassword_ref = \"vnc-pw\"\n")

        # 1. Three nodes at the same moment, from the same file, on an empty store.
        trio = [C.Node(w, i, store, target) for i in (1, 2, 3)]
        started += trio
        for n in trio:
            n.start_args = ["--instance-file", str(file)]
        for n in trio:
            n.start()
        for n in trio:
            n.ready()
        n1, n2, n3 = trio
        starts = [said(n) for n in trio]
        made = sum("made a new instance from" in t for t in starts)
        joined = sum("joined the instance from" in t for t in starts)
        if (made, joined) != (1, 2):
            raise Fail(f"of three nodes started at once, {made} made the instance and {joined} joined: want 1 and 2")
        listed = C.nodes(n1.state)
        up = sorted(name for name, n in listed.items() if n["state"] == "serving")
        if up != ["n1", "n2", "n3"]:
            raise Fail(f"salsa node list: {json.dumps(listed)[:800]}")
        cas = {run(SALSA, "ca", "show", "--state-dir", str(n.state)).stdout for n in trio}
        pins = {J.cert_sha256(n.port) for n in trio}
        if len(cas) != 1 or not next(iter(cas)).startswith("ssh-ed25519 ") or len(pins) != 1:
            raise Fail(f"the nodes differ: salsa ca show {cas}, certificates {pins}")
        J.put(n1, "/admin/secrets/vnc-pw", {"value": pw, "targets": ["dev-vnc"]}, {"If-None-Match": "*"})
        wait_for(5, "the VNC password saved at node 1 on node 2", lambda: "vnc-pw" in J.secret_names(n2.state))
        p = run(SALSA_DEV, "mcp", "call", "--dev", "--state-dir", str(n2.state), "--insecure", "--open", "dev-vnc",
                "observe", check=False, timeout=90)
        if p.returncode != 0 or json.loads(p.stdout or "{}").get("isError"):
            raise Fail(f"session_open dev-vnc through node 2: exit {p.returncode}: {(p.stdout or p.stderr)[-600:]}")
        print("ok: three nodes started at once from one file on an empty store are one instance: one made it, two "
              "joined, all three serving, the same SSH user CA and certificate; a VNC password saved at node 1 opens "
              "its target through node 2")

        # 2. Refusals, each before the state directory holds anything.
        damaged = w / "damaged"
        text = file.read_text()
        # One character of its line changed.
        first = text.split("sif_")[1][0]
        damaged.write_text(text.replace("sif_" + first, "sif_" + ("B" if first == "A" else "A"), 1))
        unreadable = w / "unreadable"
        shutil.copy(file, unreadable)
        os.chmod(unreadable, 0)

        def refused(state: Path, given: Path, why: list[str], config: Path | None = n1.config) -> None:
            before = sorted(str(f.relative_to(state)) for f in state.rglob("*")) if state.exists() else []
            configured = ["--config", str(config)] if config else []
            p = subprocess.run([SALSA, "serve", "--dev", "--listen", "127.0.0.1:0", "--state-dir", str(state),
                                *configured, "--webtransport", "off", "--instance-file", str(given)],
                               capture_output=True, text=True, timeout=60)
            if p.returncode == 0 or not all(w in p.stderr for w in why):
                raise Fail(f"--instance-file {given.name} should be refused ({why}): exit {p.returncode}: "
                           f"{p.stderr[-600:]}")
            after = sorted(str(f.relative_to(state)) for f in state.rglob("*")) if state.exists() else []
            if after != before:
                raise Fail(f"a refused --instance-file {given.name} changed its state directory: {before} -> {after}")

        refused(w / "fresh0", other, ["another instance's file", "the store's instance is ik-"])
        refused(n1.state, other, ["this state directory's keys are the instance ik-", "sif-"])
        refused(w / "fresh2", damaged, ["is damaged"])
        refused(w / "fresh3", unreadable, ["can't read the instance file", "ermission denied"])
        refused(w / "fresh4", w / "nothing-here", ["can't read the instance file", "No such file"])
        print("ok: another instance's file (on a new state directory, and on a node's, naming both), a damaged file "
              "and one the node can't read are refused with the reason, and leave the state directory as it was")

        # 3. A fourth node later; the file changed; a node replaced.
        n4 = C.Node(w, 4, store, target)
        started.append(n4)
        n4.start_args = ["--instance-file", str(file)]
        n4.start()
        n4.ready()
        if "joined the instance from" not in said(n4):
            raise Fail(f"node 4 didn't join from the file: {n4.tail()}")
        changed = w / "instance-2"
        out = run(SALSA, "node", "file", str(changed), "--state-dir", str(n1.state)).stdout
        if "It replaces sif-" not in out:
            raise Fail(f"salsa node file on node 1: {out}")
        refused(w / "fresh5", file, ["was replaced at"])
        # The instance's own file on another store, one with no instance (a mistyped database, an
        # unshared volume), or with no --config (the state directory's own salsa.db): refused,
        # naming the instance and the store, and no second instance made under it.
        instance = C.sql(store, "SELECT instance_key_id FROM instance_files WHERE bundle IS NOT NULL")[0][0]
        elsewhere_db = w / "elsewhere/salsa.db"
        elsewhere = w / "elsewhere.toml"
        elsewhere.write_text(n1.config.read_text().replace(
            C.store_table(store), f"[store]\npath = {json.dumps(str(elsewhere_db))}\n"))
        if "elsewhere" not in elsewhere.read_text():
            raise Fail(f"no [store] to change in {n1.config}")
        for config in (elsewhere, None):
            refused(w / "fresh6", changed, [f"is the instance {instance}'s", "holds no instance",
                                            str(elsewhere_db) if config else "fresh6/salsa.db"], config)
        if elsewhere_db.parent.exists():
            raise Fail(f"a refused node made a store at {elsewhere_db.parent}")
        n4.kill(signal.SIGTERM)
        shutil.rmtree(n4.state)
        n5 = C.Node(w, 5, store, target)
        started.append(n5)
        n5.state = n4.state
        n5.start_args = ["--instance-file", str(changed)]
        n5.start()
        n5.ready()
        if "joined the instance from" not in said(n5):
            raise Fail(f"node 4's state directory, deleted, didn't join again from the new file: {n5.tail()}")
        listed = C.nodes(n1.state)
        if listed.get("n4", {}).get("state") != "gone" or listed.get("n5", {}).get("state") != "serving":
            raise Fail(f"after node 4's replacement: {json.dumps(listed)[:800]}")
        if listed["n4"]["key"]["id"] == listed["n5"]["key"]["id"]:
            raise Fail("the replaced node has the old one's key")
        run(SALSA, "node", "remove", "n4", "--state-dir", str(n1.state))
        if "n4" in C.nodes(n1.state):
            raise Fail("salsa node remove n4 left it listed")
        print("ok: a fourth node joins from the file later; salsa node file changes it, and a new node given the old "
              "one is refused, as the new one is on another store with no instance; node 4's state directory deleted joins again from the new file as a new node, the "
              "old one gone, and salsa node remove takes it out")

        # 4. The file's secrets nowhere they shouldn't be.
        needles: dict[str, bytes] = {}
        for name, f in (("the file", file), ("the changed file", changed)):
            line = next(l for l in f.read_text().splitlines() if l.startswith("sif_"))
            raw = base64.urlsafe_b64decode(line[4:] + "==")
            needles[f"{name}'s line"] = line.encode()
            needles[f"{name}'s base64"] = line[4 + 22:4 + 64].encode()
            needles[f"{name}'s secret"] = raw[16:48]
        for name in ("instance.key", "recording.key"):
            line = (n1.state / "keys" / name).read_text().strip()
            needles[name] = line.encode()
            needles[f"{name}'s bytes"] = base64.urlsafe_b64decode(line + "=")
        ca_pem = (n1.state / "keys/ssh-user-ca").read_text()
        ca_body = base64.b64decode("".join(l for l in ca_pem.splitlines() if not l.startswith("-----")))
        for at in range(0, len(ca_body) - 32, 4):
            needles[f"the CA's key bytes at {at}"] = ca_body[at:at + 32]
        files = int(C.sql(store, "SELECT count(*) FROM instance_files WHERE bundle IS NOT NULL")[0][0])
        if files != 1:
            raise Fail(f"the store holds {files} instance files' bundles: want 1, or the search finds nothing to find")
        places = {"the store": store_bytes(store)}
        for n in (n1, n2, n3, n5):
            places[f"node {n.i}'s log"] = n.log.read_bytes()
        read = closed = 0
        for n in (n1, n2, n3, n5):
            for pid, comm in C.session_processes(n.proc.pid):
                for what in ("cmdline", "environ"):
                    try:
                        places[f"node {n.i}'s {comm} ({pid}) {what}"] = Path(f"/proc/{pid}/{what}").read_bytes()
                        read += 1
                    except PermissionError:
                        closed += 1  # not dumpable: no other process of the user reads it either
                    except (FileNotFoundError, ProcessLookupError):
                        pass
        found = [f"{needle} in {place}" for place, held in places.items() for needle, value in needles.items()
                 if value in held]
        if found:
            raise Fail(f"found {found[:5]}")
        print(f"ok: the files' secrets and the instance's keys are in none of the store's bytes, the 4 nodes' logs "
              f"and {read} cmdlines and environs of their processes ({closed} not dumpable, so unread)")
        status = 0
    except Fail as e:
        print(f"FAIL: {e}")
        for n in started:
            print(f"--- node {n.i}'s log, its end:\n{n.tail()}")
    finally:
        for n in started:
            n.kill(signal.SIGTERM)
        for p in procs:
            try:
                os.killpg(p.pid, signal.SIGTERM)
                p.wait(timeout=10)
            except (ProcessLookupError, subprocess.TimeoutExpired):
                pass
        shutil.rmtree(w, ignore_errors=True)
    return status


if __name__ == "__main__":
    sys.exit(main())
