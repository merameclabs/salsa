#!/usr/bin/env python3
"""The nodes' trust, black-box: each node has a key of its own, which the store publishes; a node
proves itself to another with a signed hello; an admin removes a node. Two `salsa serve --dev` on
one SQLite store (`[store] path`), node 2 joined with a token. With `--postgres`
(under `tools/pg-scratch run`) the store is a Postgres database: cluster.py's `use_store`.

1. `salsa node list --json` shows each node's key: an id (`nk-` and the first 8 bytes of the public
   key's SHA-256, in hex) and a 32-byte Ed25519 public key, a joined node's from its join, each its
   own.
2. A hello (`salsa-dev node hello`, made by hand from a state directory's key) from node 2 to node
   1 is taken, and node 1's hello back is signed by node 1's key in the store. The same hello again
   is refused (`replayed`); one signed by no node's key (`bad_signature`), by another node's
   (`another_node`), too old (`stale`) or for another node (`not_for_me`) is refused with the
   reason.
3. `salsa node remove n2` refuses a running node without `--force`, naming it; with it, node 2 stops
   within 5 s, exit 3, saying it was removed; `salsa node list` no longer shows it; its hello to node
   1 is refused (`removed`); its state directory's start is refused, exit 3, naming `--join`; a new token
   joins a node of the same name on a new state directory, with a new key, whose hello is taken.

Every wait has a deadline. It prints `ok: …` lines, or `FAIL: …` and exits 1.
"""

from __future__ import annotations

import base64
import hashlib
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


def cluster_module():
    loader = importlib.machinery.SourceFileLoader("salsa_cluster_check", str(HERE / "cluster.py"))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


C = cluster_module()
Fail, run, wait_for, SALSA, SALSA_DEV = C.Fail, C.run, C.wait_for, C.SALSA, C.SALSA_DEV


def hello(state: Path, to, *extra: str) -> dict:
    """`salsa-dev node hello` from STATE's node to the node TO: {status, answer, answer_checked}."""
    p = run(SALSA_DEV, "node", "hello", "--state-dir", str(state), "--to", f"n{to.i}", "--url", to.url,
            "--insecure", *extra)
    return json.loads(p.stdout)


def refused(answer: dict, code: str, says: str) -> None:
    if answer["status"] != 403 or answer["answer"].get("error") != code or says not in answer["answer"].get("reason", ""):
        raise Fail(f"want a 403 {code} saying {says!r}: {answer}")
    print(f"ok: refused ({code}): {answer['answer']['reason']}")


def key_of(node: dict) -> tuple[str, bytes]:
    key = node.get("key") or {}
    public = base64.urlsafe_b64decode(key.get("public_key", "") + "==")
    if len(public) != 32 or key.get("id") != "nk-" + hashlib.sha256(public).hexdigest()[:16]:
        raise Fail(f"{node['name']}'s key isn't an id and a 32-byte public key: {node}")
    return key["id"], public


def main() -> int:
    C.use_store(sys.argv[1:])
    w = Path(tempfile.mkdtemp(prefix="cluster-trust-", dir=os.environ.get("GATE_TMP")))
    started: list = []
    status = 1
    try:
        store = w / "shared/salsa.db"
        store.parent.mkdir()
        n1, n2 = C.Node(w, 1, store, ""), C.Node(w, 2, store, "")
        started += [n1, n2]
        n1.start()
        n1.ready()
        n2.start_args = ["--join", C.join_token(n1.state)]
        n2.start()
        n2.ready()

        # 1. Each node's key, a joined node's from its join.
        listed = C.nodes(n1.state)
        k1, k2 = key_of(listed["n1"]), key_of(listed["n2"])
        if k1 == k2:
            raise Fail(f"node 1 and node 2 have one key: {k1[0]}")
        print(f"ok: salsa node list shows each node's own key: n1 {k1[0]}, n2 {k2[0]}")

        # 2. A hello taken, and each refusal with its reason.
        nonce = "00" * 15 + os.urandom(1).hex()
        good = hello(n2.state, n1, "--nonce", nonce)
        if good["status"] != 200 or good["answer_checked"] is not True:
            raise Fail(f"node 2's hello to node 1 wasn't taken, or node 1's answer isn't its own: {good}")
        print("ok: node 2's hello taken by node 1, and node 1's hello back signed by its key in the store")
        refused(hello(n2.state, n1, "--nonce", nonce), "replayed", "used once")
        refused(hello(n2.state, n1, "--random-key"), "bad_signature", "isn't signed by n2's key")
        refused(hello(n1.state, n1, "--from", "n2"), "another_node", "n1's key signed it")
        refused(hello(n2.state, n1, "--age-s", "90"), "stale", "made 90.")
        p = run(SALSA_DEV, "node", "hello", "--state-dir", str(n2.state), "--to", "n3", "--url", n1.url, "--insecure")
        refused(json.loads(p.stdout), "not_for_me", "for n3, and this node is n1")

        # 3. Removed.
        p = run(SALSA, "node", "remove", "n2", "--state-dir", str(n1.state), check=False)
        if p.returncode != 1 or "n2 is running (at " not in p.stderr or "--force" not in p.stderr:
            raise Fail(f"removing a running node without --force: exit {p.returncode}: {p.stderr}")
        print(f"ok: a running node isn't removed without --force: {p.stderr.strip()}")
        at = time.monotonic()
        p = run(SALSA, "node", "remove", "n2", "--force", "--state-dir", str(n1.state))
        print(f"ok: {p.stdout.strip()}")
        wait_for(5, "node 2 to stop", lambda: n2.proc.poll() is not None)
        stopped = time.monotonic() - at
        if n2.proc.returncode != 3 or "was removed from the instance" not in n2.tail():
            raise Fail(f"node 2 ended (exit {n2.proc.returncode}), not saying it was removed: {n2.tail()}")
        print(f"ok: node 2 stopped {stopped:.1f} s after its removal, exit 3, saying why")
        if "n2" in C.nodes(n1.state):
            raise Fail(f"salsa node list still shows n2: {C.nodes(n1.state)}")
        print("ok: salsa node list no longer shows n2")
        refused(hello(n2.state, n1), "removed", "n2 was removed")
        n2.start()
        wait_for(60, "node 2's start to end", lambda: n2.proc.poll() is not None)
        if n2.proc.returncode != 3 or "--join" not in n2.tail() or "was removed" not in n2.tail():
            raise Fail(f"node 2's state directory's start: exit {n2.proc.returncode}, not 3 naming --join: {n2.tail()}")
        print("ok: node 2's state directory's start is refused, exit 3, naming --join")
        if "n2" in C.nodes(n1.state):
            raise Fail("the refused start listed n2 again")

        again = C.Node(w, 2, store, "")
        again.state = w / "node2-again"
        again.log = w / "node2-again.log"
        started.append(again)
        again.start_args = ["--join", C.join_token(n1.state)]
        again.start()
        again.ready()
        k2b = key_of(C.nodes(n1.state)["n2"])
        if k2b == k2:
            raise Fail("the node joined again has the removed node's key")
        taken = hello(again.state, n1)
        if taken["status"] != 200 or taken["answer_checked"] is not True:
            raise Fail(f"the node joined again: its hello wasn't taken: {taken}")
        refused(hello(n2.state, n1), "bad_signature", "isn't signed by n2's key")
        print(f"ok: a new token joined a node named n2 again, with a new key ({k2b[0]}), whose hello is taken")
        if n1.proc.poll() is not None:
            raise Fail(f"node 1 ended: {n1.tail()}")
        status = 0
    except Fail as e:
        print(f"FAIL: {e}")
        for node in started:
            print(f"--- node {node.i} ({node.state.name}):\n{node.tail()}")
    finally:
        for node in started:
            node.kill(signal.SIGTERM)
        shutil.rmtree(w, ignore_errors=True)
    return status


if __name__ == "__main__":
    sys.exit(main())
