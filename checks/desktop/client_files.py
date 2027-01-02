#!/usr/bin/env python3
"""The files of a computer reached through its Salsa client, black-box: two `salsa serve --dev` on
one store, and the build's `salsa-client` (`--vnc test-pattern`) with a home of its own. The client
links to node 1, through a proxy of the check's own, and the person's desktop is open on node 2, so each stream of files is asked of
node 1 and carried. Everything goes through the REST API a page uses.

1. `session_files` says the folder way is ready, both ways, with nothing set up; browsing starts in
   the computer's Downloads.
2. Up and down again, each file's SHA-256 compared with the computer's own file and the API's
   `sha256`: 0 bytes, 1 byte, a byte more than a part, and a name with spaces, quotes and letters
   outside ASCII. No temporary file stays.
3. An upload whose part breaks off goes on from the transfer's `offset`, and is whole. A download
   cut in the middle goes on with `Range` and `If-Range`.
4. An upload cancelled halfway leaves nothing in the folder.
5. `--mb N` (64): a file of N MB up, then down, while the peak memory of the client and of each
   node's processes grows by less than 64 MB: nothing holds the file.
6. Node 1 is drained while a download runs: the client's link moves to node 2, and the download
   ends whole.
7. The client run again with `--files off`: the way isn't ready, `why_not` `client_off`, and a
   transfer is refused.

Every wait has a deadline. It prints `ok: …` lines, or `FAIL: …` and exits 1.
"""

from __future__ import annotations

import argparse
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
import urllib.parse
from contextlib import closing
from pathlib import Path

SANDBOX = Path(__file__).resolve().parent.parent / "sandbox"


def load(name: str, path: Path):
    loader = importlib.machinery.SourceFileLoader(name, str(path))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    loader.exec_module(module)
    return module


K = load("salsa_cluster_clients_check", SANDBOX / "cluster_clients.py")
C = K.C
Fail, run, wait_for, SALSA, SALSA_DEV = C.Fail, C.run, C.wait_for, C.SALSA, C.SALSA_DEV
MB = 1_000_000
TLS = ssl._create_unverified_context()


def block(at: int) -> bytes:
    """The made file's MB number AT: no two alike, and made again at will."""
    return hashlib.shake_128(b"salsa %d" % at).digest(4096) * 244 + at.to_bytes(576, "big")


class Api:
    """The API at NODE, as `--dev`'s browser."""

    def __init__(self, node):
        self.node = node

    def open(self, method: str, path: str, body=None, headers: dict | None = None, timeout: float = 60):
        c = http.client.HTTPSConnection("127.0.0.1", self.node.port, context=TLS, timeout=timeout)
        c.request(method, f"/api/v1{path}", body=body,
                  headers={"Sec-Fetch-Site": "same-origin", "Origin": self.node.url, **(headers or {})})
        return c, c.getresponse()

    def json(self, method: str, path: str, body=None, want: tuple = (200, 201)) -> dict:
        data = None if body is None else json.dumps(body)
        c, r = self.open(method, path, data, {"Content-Type": "application/json"} if data else None)
        with closing(c):
            said = r.read()
        if r.status not in want:
            raise Fail(f"{method} {path} answered {r.status}: {said[:500]!r}")
        return {"status": r.status, **(json.loads(said) if said else {})}


class Files:
    """The files of the session ID."""

    def __init__(self, api: Api, session: str):
        self.api, self.at = api, f"/live-sessions/{session}"

    def start(self, **body) -> dict:
        return self.api.json("POST", f"{self.at}/transfers", {"way": "folder", **body})

    def get(self, transfer: str) -> dict:
        return self.api.json("GET", f"{self.at}/transfers/{transfer}")

    def part(self, transfer: str, offset: int, data: bytes) -> None:
        path = f"{self.at}/transfers/{transfer}/files/0?offset={offset}"
        c, r = self.api.open("POST", path, data, {"Content-Type": "application/octet-stream"})
        with closing(c):
            said = r.read()
        if r.status != 200:
            raise Fail(f"the part at {offset} answered {r.status}: {said[:500]!r}")

    def ended(self, transfer: str, state: str = "done") -> dict:
        last: dict = {}

        def there():
            last.update(self.get(transfer))
            return last["state"] in ("done", "failed", "cancelled")
        wait_for(30, f"the transfer {transfer} ended", there)
        if last["state"] != state:
            raise Fail(f"the transfer is {last['state']}, not {state}: {json.dumps(last)[:600]}")
        return last

    def upload(self, name: str, data: bytes) -> dict:
        t = self.start(direction="upload", files=[{"name": name, "size": len(data)}])
        step = t["part_bytes"]
        for at in range(0, max(len(data), 1), step):
            self.part(t["id"], at, data[at:at + step])
        return self.ended(t["id"])["files"][0]

    def url(self, path: str) -> str:
        t = self.start(direction="download", paths=[path])
        return urllib.parse.urlsplit(t["url"])._replace(scheme="", netloc="").geturl().removeprefix("/api/v1")

    def download(self, path: str) -> bytes:
        c, r = self.api.open("GET", self.url(path))
        with closing(c):
            said = r.read()
        if r.status != 200:
            raise Fail(f"downloading {path} answered {r.status}: {said[:500]!r}")
        return said


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def file_sha(path: Path) -> str:
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def peak_mb(pids: list[int]) -> float:
    """The peaks of the processes PIDS' own memory, added up."""
    total = 0
    for pid in pids:
        try:
            status = Path(f"/proc/{pid}/status").read_text()
        except OSError:
            continue
        total += sum(int(line.split()[1]) for line in status.splitlines() if line.startswith("VmHWM:"))
    return total * 1024 / MB


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--mb", type=int, default=64, help="the big file's size")
    args = parser.parse_args()
    if not os.access(K.CLIENT, os.X_OK):
        raise SystemExit(f"{K.CLIENT} is missing (the build.release check builds it)")
    w = Path(tempfile.mkdtemp(prefix="client-files-", dir=os.environ.get("GATE_TMP")))
    started, clients = [], []
    probe = proxy = None
    status = 1
    try:
        home = w / "home"
        downloads = home / "Downloads"
        downloads.mkdir(parents=True)
        # The client's own home, and no desktop session of this machine's to ask about.
        os.environ["HOME"] = str(home)
        store = w / "shared/salsa.db"
        store.parent.mkdir()
        n1, n2 = (C.Node(w, i, store, "") for i in (1, 2))
        started += [n1, n2]
        n1.start()
        n1.ready()
        n2.start_args = ["--join", C.join_token(n1.state)]
        n2.start()
        n2.ready()

        def target(*a: str) -> str:
            return run(SALSA, "target", *a, "--state-dir", str(n1.state)).stdout

        target("add", "box", "--kind", "vnc", "--client")
        pin = next(line.split("sha256=", 1)[1][:64] for line in n1.log.read_text().splitlines()
                   if "self-signed certificate sha256=" in line)
        code = target("code", "box").splitlines()[0]
        cluster = load("salsa_harness_cluster", C.ROOT / "tools/harness/cluster")
        proxy = cluster.Front(0, [n1.port])
        threading.Thread(target=proxy.serve_forever, daemon=True).start()
        front = f"https://127.0.0.1:{proxy.port}"
        config = str(w / "client.json")
        client = K.Client(w, "a", ["enrol", front, code, "--pin", pin, "--vnc", "test-pattern", "--config", config])
        clients.append(client)
        client.wait_linked()
        wait_for(5, "the client's link placed at n1", lambda: K.linked(store) == "n1")

        def desktop() -> tuple[subprocess.Popen, str]:
            """A person's desktop held open on node 2, and its session's id."""
            p = subprocess.Popen([SALSA_DEV, "probe", "desktop", "--url", K.swp(n2.port), "--insecure", "--target",
                                  "box", "--hold-ms", "3600000"], stdout=open(w / "probe.out", "ab"),
                                 stderr=open(w / "probe.err", "ab"), stdin=subprocess.DEVNULL, start_new_session=True)
            found: list[str] = []

            def there():
                found[:] = [s["id"] for s in Api(n2).json("GET", "/live-sessions")["items"] if s["target"] == "box"]
                return found
            try:
                wait_for(20, "the desktop's session open", there)
            except Fail:
                p.kill()
                raise
            return p, found[0]

        # 1. Ready, with nothing set up.
        probe, session = desktop()
        files = Files(Api(n2), session)

        def way() -> dict:
            ways = files.api.json("GET", f"{files.at}/files")["ways"]
            return next((way for way in ways if way["way"] == "folder"), {})
        if (way().get("ready"), way().get("upload"), way().get("download")) != (True, True, True):
            raise Fail(f"the folder way isn't ready: {way()}")
        listed = files.api.json("GET", f"{files.at}/folder")
        if Path(listed["path"]).resolve() != downloads.resolve():
            raise Fail(f"browsing starts in {listed['path']}, not {downloads}")
        print("ok: the folder way is ready with nothing set up, and starts in the computer's Downloads")

        # 2. Small, odd and a byte more than a part, both ways.
        part = files.api.json("GET", f"{files.at}/files")["part_bytes"]
        sample = b"".join(block(i) for i in range(part // MB + 2))
        for name, size in [("empty.bin", 0), ("one.bin", 1), ("part.bin", part + 1),
                           ("Übung 'eins' \"zwei\" 日本語.txt", 70_000)]:
            data = sample[:size]
            said = files.upload(name, data)
            there = downloads / name
            if not there.is_file() or there.read_bytes() != data or said["sha256"] != sha(data):
                raise Fail(f"{name} isn't what was uploaded: {json.dumps(said)[:400]}")
            if files.download(str(there)) != data:
                raise Fail(f"{name} isn't what was downloaded")
        names = sorted(p.name for p in downloads.iterdir())
        if len(names) != 4:
            raise Fail(f"more than the four files are in Downloads: {names}")
        print(f"ok: 0 bytes, 1 byte, {part + 1} bytes and an odd name went up and down with the same SHA-256")

        # 3. Broken off, and gone on.
        data = sample[:part + 1000]
        t = files.start(direction="upload", files=[{"name": "broken.bin", "size": len(data)}])
        c = http.client.HTTPSConnection("127.0.0.1", n2.port, context=TLS, timeout=20)
        c.putrequest("POST", f"/api/v1{files.at}/transfers/{t['id']}/files/0?offset=0")
        for k, v in {"Sec-Fetch-Site": "same-origin", "Origin": n2.url, "Content-Length": str(part),
                     "Content-Type": "application/octet-stream"}.items():
            c.putheader(k, v)
        c.endheaders()
        c.send(data[:part // 2])
        time.sleep(0.5)
        c.close()
        time.sleep(0.5)
        at = files.get(t["id"])["files"][0]["offset"]
        while at < len(data):
            step = data[at:at + part]
            files.part(t["id"], at, step)
            at += len(step)
        files.ended(t["id"])
        if (downloads / "broken.bin").read_bytes() != data:
            raise Fail("the upload that broke off isn't whole")
        url = files.url(str(downloads / "broken.bin"))
        c, r = files.api.open("GET", url)
        with closing(c):
            tag, first = r.headers["ETag"], r.read(100_000)
        c, r = files.api.open("GET", url, headers={"Range": f"bytes={len(first)}-", "If-Range": tag or ""})
        with closing(c):
            rest = r.read()
        if r.status != 206 or first + rest != data:
            raise Fail(f"the download cut at {len(first)} went on with {r.status}, {len(rest)} bytes")
        print("ok: an upload broken off in a part and a download cut in the middle went on, and are whole")

        # 4. Cancelled: nothing stays.
        before = sorted(p.name for p in downloads.iterdir())
        t = files.start(direction="upload", files=[{"name": "never.bin", "size": 3 * part}])
        files.part(t["id"], 0, sample[:part])
        files.api.json("POST", f"{files.at}/transfers/{t['id']}/cancel", want=(200, 202, 204))
        wait_for(10, "the cancelled upload's file gone",
                 lambda: sorted(p.name for p in downloads.iterdir()) == before)
        print("ok: an upload cancelled halfway left nothing in the folder")

        # 5. The big one, made as it goes.
        size = args.mb * MB
        processes = {"the client": [client.proc.pid],
                     **{f"node {n.i}": [pid for pid, _ in C.session_processes(n.proc.pid)] for n in (n1, n2)}}
        peaks = {who: peak_mb(pids) for who, pids in processes.items()}
        t = files.start(direction="upload", files=[{"name": "big.bin", "size": size}])
        want, buffer, at, made, began = hashlib.sha256(), b"", 0, 0, time.monotonic()
        while at < size:
            while len(buffer) < part and made < args.mb:
                piece = block(made)
                want.update(piece)
                buffer += piece
                made += 1
            step, buffer = buffer[:part], buffer[part:]
            files.part(t["id"], at, step)
            at += len(step)
        said = files.ended(t["id"])["files"][0]
        up = time.monotonic() - began
        if not said["sha256"] == want.hexdigest() == file_sha(downloads / "big.bin"):
            raise Fail(f"the {args.mb} MB upload isn't what was sent: {said}")

        def read_big(after_first=lambda: None) -> float:
            began, got, n = time.monotonic(), hashlib.sha256(), 0
            c, r = files.api.open("GET", files.url(str(downloads / "big.bin")))
            with closing(c):
                while piece := r.read(MB):
                    if n == 0:
                        after_first()
                    n += len(piece)
                    got.update(piece)
            if (n, got.hexdigest()) != (size, want.hexdigest()):
                raise Fail(f"the {args.mb} MB download isn't the file: {n} bytes")
            return time.monotonic() - began
        down = read_big()
        grew = {who: peak_mb(pids) - peaks[who] for who, pids in processes.items()}
        if any(more >= 64 for more in grew.values()):
            raise Fail(f"memory grew with the {args.mb} MB file, in MB: {grew}")
        print(f"ok: {args.mb} MB up at {args.mb / up:.0f} MB/s and down at {args.mb / down:.0f} MB/s; peak memory "
              + ", ".join(f"{who} +{more:.0f} MB" for who, more in grew.items()))

        if probe.poll() is not None:
            raise Fail(f"the desktop's probe ended ({probe.returncode}): {(w / 'probe.err').read_text()[-600:]}"
                       f"{(w / 'probe.out').read_text()[-600:]}")

        # 6. The link's node drained under a download.
        proxy.to = [n2.port]

        def drain() -> None:
            """Drains node 1, and reads no more of the download until its stream has moved."""
            Api(n2).json("POST", "/admin/nodes/n1/drain", {})
            wait_for(15, "the download's stream dialed again through node 2",
                     lambda: "a client's stream dialed again" in n2.log.read_text(errors="replace"))
        read_big(drain)
        wait_for(15, "the client's link at n2", lambda: K.linked(store) == "n2")
        print("ok: node 1 drained under a download: it ended whole, and the link moved to node 2")

        # 7. No files offered.
        os.killpg(probe.pid, signal.SIGTERM)
        probe.wait(timeout=10)
        client.stop()
        client = K.Client(w, "off", ["run", "--config", config, "--files", "off"])
        clients.append(client)
        client.wait_linked()
        probe, session = desktop()
        files = Files(Api(n2), session)
        if (way().get("ready"), way().get("why_not")) != (False, "client_off"):
            raise Fail(f"a client with --files off: {way()}")
        files.api.json("POST", f"{files.at}/transfers",
                       {"way": "folder", "direction": "download", "paths": [str(downloads / "one.bin")]},
                       want=(403, 409, 503))
        print("ok: --files off: the way isn't ready, says client_off, and a transfer is refused")
        status = 0
    except Fail as e:
        print(f"FAIL: {e}")
        for n in started:
            print(f"--- node {n.i}'s log:\n{n.tail()}")
        for c in clients:
            print(f"--- client {c.name}:\n{c.tail()}")
    finally:
        if probe and probe.poll() is None:
            os.killpg(probe.pid, signal.SIGTERM)
            probe.wait(timeout=10)
        for c in clients:
            try:
                c.stop()
            except Exception:
                pass
        if proxy:
            proxy.close()
        for n in started:
            n.kill(signal.SIGTERM)
        if status == 0:
            shutil.rmtree(w, ignore_errors=True)
    return status


if __name__ == "__main__":
    sys.exit(main())
