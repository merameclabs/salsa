#!/usr/bin/env python3
"""A node's join, black-box: a node joins with one token, and the instance's keys and vault stay the
same on every node. Two `salsa serve --dev` on one SQLite store (`[store] path`), node 2 made by
`salsa node token` on node 1 and `salsa serve --join TOKEN` on a new state directory: no copy of
`keys/`.

1. A token refused, with the reason, before the new state directory holds anything of the
   instance's: one that isn't a token's form, one of no such id, one with a wrong secret, one that
   ended (its hour, made to pass in the store), and one used already.
2. Node 2 joined: `salsa ca show` prints the same key on both; both serve the same certificate
   (its SHA-256, which a Salsa client's `--pin` is); `salsa node list` lists both. A node started
   on the store without a join (keys of its own) is refused, naming `--join`, and isn't listed.
3. The vault, the same within 5 s: a VNC target's password saved through node 1's API opens that
   target (an agent's session_open, VNC authentication) through node 2; a provider's key saved
   through node 2's API is set on node 1; a secret removed through node 2 is gone on node 1; one
   set with `salsa secret set` on node 1 is on node 2.
4. The store's bytes (the SQLite file and its WAL; on Postgres every table's rows as `COPY … (FORMAT
   binary)` writes them, each value's own bytes), with a token made and unused, hold none of the
   secrets' values, the CA's private key, the instance key or the recording key.

With `--postgres` (under `tools/pg-scratch run`) the store is a Postgres database: cluster.py's
`use_store`.

Every wait has a deadline. It prints `ok: …` lines, or `FAIL: …` and exits 1.
"""

from __future__ import annotations

import base64
import hashlib
import importlib.machinery
import importlib.util
import json
import os
import secrets
import shutil
import signal
import socket
import ssl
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
Fail, run, wait_for, SALSA, SALSA_DEV = C.Fail, C.run, C.wait_for, C.SALSA, C.SALSA_DEV
A = C.agent_run_module()
token = C.join_token


def cert_sha256(port: int) -> str:
    ctx = ssl.create_default_context()
    ctx.check_hostname = False
    ctx.verify_mode = ssl.CERT_NONE
    with socket.create_connection(("127.0.0.1", port), timeout=10) as raw:
        with ctx.wrap_socket(raw, server_hostname="localhost") as tls:
            return hashlib.sha256(tls.getpeercert(binary_form=True)).hexdigest()


def secret_names(state: Path) -> set[str]:
    out = json.loads(run(SALSA, "secret", "list", "--json", "--state-dir", str(state)).stdout)
    return {s["name"] for s in out["secrets"]}


def put(node, path: str, body: dict, headers: dict) -> None:
    status, doc = A.api(node.url, "PUT", path, body, headers)
    if status not in (200, 201):
        raise Fail(f"PUT {path} at node {node.i}: {status} {doc}")


def main() -> int:
    C.use_store(sys.argv[1:])
    w = Path(tempfile.mkdtemp(prefix="cluster-join-", dir=os.environ.get("GATE_TMP")))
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
        line = vnc.stdout.readline() if vnc.stdout else ""
        if not line.startswith("{"):
            raise Fail(f"salsa-dev testenv vnc didn't start: {line!r}")
        info = json.loads(line)
        target = ("[[target]]\nname = \"dev-vnc\"\nkind = \"vnc\"\nhost = \"127.0.0.1\"\n"
                  f"port = {info['port']}\npassword_ref = \"vnc-pw\"\n")
        n1, n2 = C.Node(w, 1, store, target), C.Node(w, 2, store, target)
        started += [n1, n2]
        n1.start()
        n1.ready()

        # 1. Refusals, each before the new state directory holds anything of the instance's.
        good = token(n1.state)
        raw = base64.urlsafe_b64decode(good[4:] + "==")
        wrong_secret = "snj_" + base64.urlsafe_b64encode(raw[:16] + secrets.token_bytes(32)).decode().rstrip("=")
        no_such = "snj_" + base64.urlsafe_b64encode(secrets.token_bytes(48)).decode().rstrip("=")
        ended = token(n1.state)
        # wall clock: a token's end is Unix seconds in the store, as the server's.
        C.sql(store, f"UPDATE join_tokens SET expires_at = {int(time.time()) - 1} "
                     f"WHERE id = '{base64.urlsafe_b64decode(ended[4:] + '==')[:16].hex()}'")
        cases = [("snj_garbage", "isn't a join token"), (no_such, "no join token of this instance"),
                 (wrong_secret, "secret is wrong"), (ended, "ended at")]

        def refused(tok: str, why: str, k: int) -> None:
            state = w / f"refused{k}"
            p = subprocess.run([SALSA, "serve", "--dev", "--listen", "127.0.0.1:0", "--state-dir", str(state),
                                "--config", str(n2.config), "--webtransport", "off", "--join", tok],
                               capture_output=True, text=True, timeout=60)
            if p.returncode == 0 or why not in p.stderr:
                raise Fail(f"--join with a token that should be refused ({why}) exited {p.returncode}: "
                           f"{p.stderr[-600:]}")
            held = sorted(str(f.relative_to(state)) for f in state.rglob("*")) if state.exists() else []
            if held:
                raise Fail(f"a refused --join ({why}) left {held} in its state directory")

        for k, (tok, why) in enumerate(cases):
            refused(tok, why, k)

        # Node 2 joins with the good token; a second use is refused.
        n2.start_args = ["--join", good]
        n2.start()
        n2.ready()
        refused(good, "was used at", len(cases))
        print("ok: a token that isn't one, of no such id, with a wrong secret, that ended, or used already is "
              "refused with the reason, and leaves its state directory empty")

        # 2. The same CA, the same certificate, both listed.
        cas = [run(SALSA, "ca", "show", "--state-dir", str(n.state)).stdout for n in (n1, n2)]
        if cas[0] != cas[1] or not cas[0].startswith("ssh-ed25519 "):
            raise Fail(f"salsa ca show differs: {cas}")
        pins = [cert_sha256(n.port) for n in (n1, n2)]
        if pins[0] != pins[1]:
            raise Fail(f"the nodes serve different certificates: {pins}")
        listed = C.nodes(n1.state)
        if {"n1", "n2"} - set(listed):
            raise Fail(f"salsa node list: {sorted(listed)}")
        # A node that didn't join (its own new keys) is refused before it is listed.
        stranger = C.Node(w, 3, store, target)
        started.append(stranger)
        stranger.start()
        try:
            stranger.proc.wait(timeout=60)
        except subprocess.TimeoutExpired:
            raise Fail("a node with keys of its own started on the instance's store") from None
        if "another instance's" not in stranger.tail() or "n3" in C.nodes(n1.state):
            raise Fail(f"a node with keys of its own wasn't refused (or is listed): {stranger.tail()}")
        print("ok: node 2 joined: the same SSH user CA and the same certificate as node 1, both listed; a node "
              "that didn't join is refused, naming --join, and isn't listed")

        # 3. The vault, the same within 5 s.
        put(n1, "/admin/secrets/vnc-pw", {"value": pw, "targets": ["dev-vnc"]}, {"If-None-Match": "*"})
        wait_for(5, "the VNC password saved at node 1 on node 2", lambda: "vnc-pw" in secret_names(n2.state))
        p = run(SALSA_DEV, "mcp", "call", "--dev", "--state-dir", str(n2.state), "--insecure", "--open", "dev-vnc",
                "observe", check=False, timeout=90)
        if p.returncode != 0 or json.loads(p.stdout or "{}").get("isError"):
            raise Fail(f"session_open dev-vnc through node 2: exit {p.returncode}: {(p.stdout or p.stderr)[-600:]}")
        provider = {"kind": "openai", "model": "m-1", "base_url": "https://llm.example.test/v1", "roles": [],
                    "key": "sk-" + secrets.token_hex(12)}
        put(n2, "/admin/providers/p1", provider, {"If-None-Match": "*"})

        def key_set() -> bool:
            # Node 1's vault, which its keys process reads at each run's call to the provider.
            held = n1.state / "keys/vault/providers/p1.key"
            return held.exists() and held.read_text() == provider["key"]

        wait_for(5, "the provider's key saved at node 2 set on node 1", key_set)
        status_, doc = A.api(n2.url, "DELETE", "/admin/secrets/vnc-pw", None, {"If-Match": "*"})
        if status_ != 204:
            raise Fail(f"DELETE the secret at node 2: {status_} {doc}")
        wait_for(5, "the secret removed at node 2 gone on node 1", lambda: "vnc-pw" not in secret_names(n1.state))
        cli_value = "cli-" + secrets.token_hex(8)
        run(SALSA, "secret", "set", "from-cli", "--target", "dev-vnc", "--state-dir", str(n1.state),
            stdin=cli_value + "\n")
        wait_for(5, "a secret set with salsa secret set on node 1 on node 2",
                 lambda: "from-cli" in secret_names(n2.state))
        print("ok: within 5 s: a VNC password saved at node 1 opens its target through node 2; a provider's key "
              "saved at node 2 is set on node 1; a removal at node 2 and salsa secret set at node 1 reach the other")

        # 4. The store's bytes hold no secret's value and no private key.
        token(n1.state)
        sealed = int(C.sql(store, "SELECT count(*) FROM vault_entries WHERE sealed IS NOT NULL")[0][0])
        bundles = int(C.sql(store, "SELECT count(*) FROM join_tokens WHERE bundle IS NOT NULL")[0][0])
        if sealed < 2 or bundles < 1:
            raise Fail(f"the store holds {sealed} sealed vault entries and {bundles} token bundles: want 2 and 1 "
                       "at least, or the search below finds nothing for want of anything to find")
        if C.POSTGRES:
            held = b""
            for (table,) in C.sql(store, "SELECT tablename FROM pg_tables WHERE schemaname = 'public'"):
                held += subprocess.run(["psql", C.POSTGRES, "-X", "-q", "-c",
                                        f'COPY "{table}" TO STDOUT (FORMAT binary)'],
                                       capture_output=True, check=True, timeout=60).stdout
        else:
            held = b"".join(f.read_bytes() for f in store.parent.iterdir() if f.name.startswith("salsa.db"))
        ca_pem = (n1.state / "keys/ssh-user-ca").read_text()
        ca_body = base64.b64decode("".join(l for l in ca_pem.splitlines() if not l.startswith("-----")))
        needles = {"the VNC password": pw.encode(), "the provider's key": provider["key"].encode(),
                   "salsa secret set's value": cli_value.encode()}
        for name in ("instance.key", "recording.key"):
            line = (n1.state / "keys" / name).read_text().strip()
            needles[name] = line.encode()
            needles[f"{name}'s bytes"] = base64.urlsafe_b64decode(line + "=")
        for k, line in enumerate(l for l in ca_pem.splitlines() if not l.startswith("-----")):
            needles[f"the CA's PEM line {k}"] = line.encode()
        for at in range(0, len(ca_body) - 32, 4):
            needles[f"the CA's key bytes at {at}"] = ca_body[at:at + 32]
        found = [name for name, needle in needles.items() if needle in held]
        if found:
            raise Fail(f"the store's bytes hold {found}")
        print(f"ok: the store's bytes ({len(held)} of them, a token unused) hold no secret's value, nor the CA's "
              "private key, the instance key or the recording key")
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
