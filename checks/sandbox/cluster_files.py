#!/usr/bin/env python3
"""A session's files through another node, and past its edge's death, black-box. Two `salsa serve
--dev` on one SQLite store (`[store] path`), node 2 joined with a token, and a test sshd; a terminal
opened at node 1 and held through node 2 (cluster_relay.py's `Held`). Every file here goes through
node 2.

1. A big upload in parts, four at a time, arrives whole: the target's file has the bytes' SHA-256,
   and so has the download of it, a range of it, and the entry of its folder's ZIP. Meanwhile no
   process of either node grows by more than 200 MiB, however large the file: the bytes stream
   through both nodes; and another terminal's echo through node 2 stays under 250 ms at p50.
2. A download read slowly: after 1 MiB nothing is read for 35 s, past every timeout on the way.
   Nothing is read ahead without bound (the nodes' memory, as in 1), and the rest then comes, whole.
3. Node 1's edge killed (kill -9) in the middle of an upload, `salsa serve` and the session's adapter
   staying. The started again edge answers 404 for the transfer, and the same file started again
   goes on where the adapter was, not at 0; the file arrives whole. A download broken off by the
   kill goes on with a `Range`, its `If-Range` the `ETag` from before.

`--mib N` sets the big file's size (default 256). Every wait has a deadline. It prints `ok: …`
lines, or `FAIL: …` and exits 1.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import hashlib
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
from pathlib import Path

HERE = Path(__file__).resolve().parent


def load(name: str, file: str):
    loader = importlib.machinery.SourceFileLoader(name, str(HERE / file))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


R = load("salsa_cluster_relay_check", "cluster_relay.py")
C = R.C
Fail, run, wait_for, SALSA, SALSA_DEV = C.Fail, C.run, C.wait_for, C.SALSA, C.SALSA_DEV
MIB = 1024 * 1024
GROWTH = 200 * MIB
BLOCK = os.urandom(MIB + 7)


def piece(offset: int, length: int) -> bytes:
    """LENGTH bytes at OFFSET of the test's endless file: a random block over and over, whose length
    is no multiple of a part's or a piece's, so that no two parts are alike."""
    at = offset % len(BLOCK)
    return (BLOCK * (length // len(BLOCK) + 2))[at:at + length]


def sha_of(size: int) -> str:
    h = hashlib.sha256()
    for at in range(0, size, 8 * MIB):
        h.update(piece(at, min(8 * MIB, size - at)))
    return h.hexdigest()


def connect(node) -> http.client.HTTPSConnection:
    return http.client.HTTPSConnection("127.0.0.1", node.port, timeout=90,
                                       context=ssl._create_unverified_context())


class Files:
    """A session's files, asked of NODE."""

    def __init__(self, node, session: str):
        self.node, self.base = node, f"/api/v1/live-sessions/{session}"

    def ask(self, method: str, path: str, body: dict | bytes | None = None) -> tuple[int, dict]:
        headers = {}
        if isinstance(body, dict):
            body, headers = json.dumps(body).encode(), {"content-type": "application/json"}
        status, answer = R.request(self.node, method, f"{self.base}/{path}", body, headers)
        return status, json.loads(answer or b"{}")

    def start(self, body: dict) -> dict:
        status, t = self.ask("POST", "transfers", body)
        if status != 201:
            raise Fail(f"a transfer's start through node 2: {status} {t}")
        return t

    def upload(self, folder: Path, name: str, size: int) -> dict:
        return self.start({"direction": "upload", "way": "folder", "path": str(folder),
                           "files": [{"name": name, "size": size, "modified_at": "2027-01-01T00:00:00.5Z"}]})

    def download(self, path: Path) -> dict:
        return self.start({"direction": "download", "way": "folder", "paths": [str(path)]})

    def part(self, t: dict, offset: int, length: int) -> dict:
        status, answer = self.ask("POST", f"transfers/{t['id']}/files/0?offset={offset}", piece(offset, length))
        if status != 200:
            raise Fail(f"the part at {offset}: {status} {answer}")
        return answer

    def parts(self, t: dict, start: int, end: int, size: int) -> dict:
        """The parts from START to END of T's one file, four at a time; the last answer."""
        step = t["part_bytes"]
        with concurrent.futures.ThreadPoolExecutor(4) as pool:
            sent = [pool.submit(self.part, t, at, min(step, size - at)) for at in range(start, end, step)]
            return [s.result() for s in sent][-1]

    def open(self, t: dict, headers: dict | None = None):
        conn = connect(self.node)
        conn.request("GET", t["url"], headers=headers or {})
        return conn, conn.getresponse()


def echoes(n1, n2) -> dict:
    """How long another terminal's echoes take through N2, in ms: `p50`, `p95`."""
    p = run(SALSA_DEV, "bench", "relay", "--direct", n1.url, "--via", n2.url, "--insecure", "--terminal", "dev-ssh",
            "--rounds", "1", "--samples", "40", timeout=120)
    return json.loads(p.stdout.strip().splitlines()[-1])["terminal"]["relayed_ms"]


class Memory:
    """The most memory each process of NODES held while this was entered, over what it held then."""

    def __init__(self, nodes):
        self.nodes = nodes
        self.before: dict[int, int] = {}
        self.most: dict[int, tuple[int, str]] = {}
        self.over = threading.Event()

    def look(self) -> None:
        for n in self.nodes:
            for pid, name in C.session_processes(n.proc.pid):
                try:
                    status = Path(f"/proc/{pid}/status").read_text()
                except OSError:
                    continue
                kib = next((int(line.split()[1]) for line in status.splitlines() if line.startswith("RssAnon:")), 0)
                grown = kib * 1024 - self.before.setdefault(pid, kib * 1024)
                if grown >= self.most.get(pid, (0, ""))[0]:
                    self.most[pid] = (grown, f"node {n.i}'s {name}")

    def watch(self) -> None:
        while not self.over.wait(0.2):
            self.look()

    def __enter__(self):
        self.look()
        self.thread = threading.Thread(target=self.watch, daemon=True)
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.over.set()
        self.thread.join()

    def check(self, what: str) -> str:
        grown, who = max(self.most.values())
        if grown > GROWTH:
            raise Fail(f"{what}: {who} grew by {grown // MIB} MiB")
        return f"{who} grew the most, {grown // MIB} MiB"


def read_all(answer) -> tuple[int, str]:
    h, size = hashlib.sha256(), 0
    while data := answer.read(MIB):
        h.update(data)
        size += len(data)
    return size, h.hexdigest()


def file_sha(path: Path) -> str:
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def zipped(answer):
    """The name of the first file in a streamed ZIP, and a function that reads its next N bytes."""
    buf = b""

    def need(n: int) -> bytes:
        nonlocal buf
        while len(buf) < n:
            more = answer.read(MIB)
            if not more:
                raise Fail("the archive ended early")
            buf += more
        out, buf = buf[:n], buf[n:]
        return out

    while True:
        head = need(30)
        if head[:4] != b"PK\x03\x04":
            raise Fail(f"the archive has no file: {head[:4]!r}")
        method = int.from_bytes(head[8:10], "little")
        name = need(int.from_bytes(head[26:28], "little")).decode()
        need(int.from_bytes(head[28:30], "little"))
        if name.endswith("/"):
            # A folder: no data, but perhaps its descriptor.
            if int.from_bytes(head[6:8], "little") & 8:
                raise Fail("a folder's entry has a descriptor")
            continue
        break
    if method != 0:
        raise Fail(f"{name} is compressed: method {method}")
    return name, need


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--mib", type=int, default=256)
    args = parser.parse_args()
    # No multiple of a part or a piece.
    big = args.mib * MIB + 12345
    w = Path(tempfile.mkdtemp(prefix="cluster-files-", dir=os.environ.get("GATE_TMP")))
    started: list = []
    procs: list = []
    held: list = []
    status = 1
    try:
        store = w / "shared/salsa.db"
        store.parent.mkdir()
        first = w / "node1"
        first.mkdir(mode=0o700)
        (w / "user-ca.pub").write_text(run(SALSA, "ca", "show", "--state-dir", str(first)).stdout)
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
        h = R.Held(n1, n2, hold_s=1200)
        held.append(h)
        files = Files(n2, h.session)
        there = w / "there"
        there.mkdir()

        # 1. A big file each way.
        want = sha_of(big)
        with Memory([n1, n2]) as memory:
            at = time.monotonic()
            t = files.upload(there, "big ünï 名.bin", big)
            with concurrent.futures.ThreadPoolExecutor(1) as pool:
                echo = pool.submit(echoes, n1, n2)
                last = files.parts(t, 0, big, big)
                keys = echo.result()
            if keys["p50"] > 250:
                raise Fail(f"while the upload went, a terminal's echo through node 2 took {keys}")
            path = there / "big ünï 名.bin"
            _, t = files.ask("GET", f"transfers/{t['id']}")
            if t.get("state") != "done" or file_sha(path) != want:
                raise Fail(f"the upload through node 2: {t}, the last part's answer {last}")
            up = big / MIB / (time.monotonic() - at)
            at = time.monotonic()
            d = files.download(path)
            conn, answer = files.open(d)
            got = read_all(answer)
            if answer.status != 200 or got != (big, want):
                raise Fail(f"the download through node 2: {answer.status}, {got}, want {big} bytes")
            down = big / MIB / (time.monotonic() - at)
            etag = answer.getheader("etag")
            conn.close()
            start = big - 3 * MIB
            conn, answer = files.open(d, {"range": f"bytes={start}-", "if-range": etag})
            if answer.status != 206 or answer.read() != piece(start, big - start):
                raise Fail(f"a range through node 2: {answer.status}")
            conn.close()
            conn, answer = files.open(files.download(there))
            name, need = zipped(answer)
            digest, left = hashlib.sha256(), big
            while left:
                data = need(min(MIB, left))
                digest.update(data)
                left -= len(data)
            if name != f"{there.name}/{path.name}" or digest.hexdigest() != want:
                raise Fail(f"the folder's archive through node 2: {name}, {digest.hexdigest()}")
            conn.close()
        print(f"ok: {big} bytes through node 2 to node 1's session ({up:.0f} MiB/s) and back ({down:.0f} MiB/s), a "
              f"range and the folder's ZIP, the same bytes; "
              f"a terminal's echo meanwhile {keys['p50']:.0f} ms at p50, {keys['p95']:.0f} ms at p95; {memory.check('a big file through both nodes')}")

        # 2. Read slowly.
        with Memory([n1, n2]) as memory:
            conn, answer = files.open(files.download(path))
            digest, size = hashlib.sha256(answer.read(MIB)), MIB
            time.sleep(35)
            while data := answer.read(MIB):
                digest.update(data)
                size += len(data)
            conn.close()
            if (size, digest.hexdigest()) != (big, want):
                raise Fail(f"a download its reader left for 35 s: {size} bytes of {big}")
        print(f"ok: a download nobody read for 35 s comes whole; {memory.check('a slow reader')}")

        # 3. Node 1's edge killed.
        t = files.upload(there, "after.bin", big)
        half = big // 2 // t["part_bytes"] * t["part_bytes"]
        files.parts(t, 0, half, big)
        conn, answer = files.open(files.download(path))
        digest, size = hashlib.sha256(answer.read(MIB)), MIB
        tag = answer.getheader("etag")
        edges = [pid for pid, _ in C.session_processes(n1.proc.pid) if b"\0edge\0" in Path(f"/proc/{pid}/cmdline").read_bytes()]
        if len(edges) != 1:
            raise Fail(f"node 1's edge isn't one process: {edges} of {C.session_processes(n1.proc.pid)}")
        os.kill(edges[0], signal.SIGKILL)
        try:
            while data := answer.read(MIB):
                digest.update(data)
                size += len(data)
        except OSError:
            pass
        conn.close()
        if size >= big:
            raise Fail("the download went whole though node 1's edge died: nothing was broken off")

        def back() -> bool:
            try:
                return files.ask("GET", "files")[0] == 200
            except (http.client.HTTPException, OSError, ValueError):
                return False
        wait_for(30, "node 1's session answering for its files again", back)
        code, old = files.ask("GET", f"transfers/{t['id']}")
        if code != 404:
            raise Fail(f"the transfer from before node 1's edge died: {code} {old}, want 404")
        t = files.upload(there, "after.bin", big)
        offset = t["files"][0]["offset"]
        if offset != half:
            raise Fail(f"the upload started again after node 1's edge died goes on at {offset}, want {half}")
        files.parts(t, offset, big, big)
        if file_sha(there / "after.bin") != want:
            raise Fail("the upload that outlived node 1's edge isn't the same bytes")
        conn, answer = files.open(files.download(path), {"range": f"bytes={size}-", "if-range": tag})
        if answer.status != 206:
            raise Fail(f"a broken download's Range after node 1's edge died: {answer.status}")
        while data := answer.read(MIB):
            digest.update(data)
            size += len(data)
        conn.close()
        if (size, digest.hexdigest()) != (big, want):
            raise Fail(f"the download that outlived node 1's edge: {size} bytes of {big}, or others")
        print(f"ok: node 1's edge killed: an upload started again went on at {offset} of {big}, and a download at "
              "where it broke, both whole")
        status = 0
    except Fail as e:
        print(f"FAIL: {e}")
        for h in held:
            if h.proc.poll() is not None:
                print(f"--- the held terminal ended, {h.proc.returncode}: {h.proc.stdout.read()} {h.proc.stderr.read()[-1500:]}")
        for node in started:
            print(f"--- node {node.i} ({node.state.name}):\n{node.tail()}")
    finally:
        for h in held:
            h.stop()
        for node in started:
            node.kill(signal.SIGTERM)
        for p in procs:
            if p.poll() is None:
                os.killpg(p.pid, signal.SIGTERM)
                p.wait()
        shutil.rmtree(w, ignore_errors=True)
    return status


if __name__ == "__main__":
    sys.exit(main())
