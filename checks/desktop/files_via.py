#!/usr/bin/env python3
"""A desktop's files over SSH (`files_via`), black-box: `salsa serve --dev`, a VNC desktop (the
testenv's Xvnc) and the SSH target that moves its files (the testenv's sshd, with a home of its
own). Everything goes through the REST API a page uses.

1. A desktop that names no SSH target has no folders: `needs_setup`.
2. One that does shows the account's home, and moves files of 0 bytes, 1 byte, a byte more than a
   part and an odd name both ways, each SHA-256 compared with the file there. The login is the SSH
   target's own: a certificate for its principal, TARGET/USER.
3. `--mb N` (64): a file of N MB up, then down, with the speeds, while no process of the node grows
   by 64 MB.
4. Files closed on the SSH target alone are closed for the desktop. An admin takes the SSH target
   off while the connection is open: it ends by itself, and the folders are `needs_setup` again.
   While a desktop names it, the SSH target isn't removed.
   The desktop's recording marks each file that went.
5. A target whose host key isn't the pinned one, one whose sshd has no SFTP, and one whose sshd
   refuses the login: the folder's request says so, and the desktop goes on.

Every wait has a deadline. It prints `ok: …` lines, or `FAIL: …` and exits 1.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from contextlib import closing
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import client_files as F

C, K, Fail, run, wait_for, MB = F.C, F.K, F.Fail, F.run, F.wait_for, F.MB


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--mb", type=int, default=64, help="the big file's size")
    args = parser.parse_args()
    w = Path(tempfile.mkdtemp(prefix="files-via-", dir=os.environ.get("GATE_TMP")))
    procs: list[subprocess.Popen] = []
    node = None
    status = 1

    def testenv(*a: str) -> tuple[subprocess.Popen, dict]:
        p = subprocess.Popen([F.SALSA_DEV, "testenv", *a, "--json"], stdout=subprocess.PIPE,
                             stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL, text=True, start_new_session=True)
        procs.append(p)
        return p, json.loads(p.stdout.readline())

    def stop(p: subprocess.Popen) -> None:
        if p.poll() is None:
            os.killpg(p.pid, signal.SIGTERM)
            p.wait(timeout=10)

    try:
        store = w / "shared/salsa.db"
        store.parent.mkdir()
        home = w / "home"
        home.mkdir()
        state = w / "node1"
        state.mkdir(mode=0o700)
        (w / "user-ca.pub").write_text(run(F.SALSA, "ca", "show", "--state-dir", str(state)).stdout)
        ssh_args = ["sshd", "--user-ca", str(w / "user-ca.pub"), "--home", str(home)]
        _, sshd = testenv(*ssh_args, "--target", "lab-vm")
        _, bare = testenv(*ssh_args, "--target", "no-sftp", "--sftp-server", shutil.which("false") or "/bin/false")
        _, vnc = testenv("vnc", "--server", "tigervnc")
        node = C.Node(w, 1, store, "")
        node.start()
        node.ready()

        def target(*a: str, want: int = 0) -> str:
            p = subprocess.run([F.SALSA, "target", *a, "--state-dir", str(state)], capture_output=True, text=True,
                               timeout=30)
            if p.returncode != want:
                raise Fail(f"salsa target {' '.join(a)} exited {p.returncode}: {p.stderr}")
            return p.stdout + p.stderr

        def ssh(name: str, info: dict, pin: str | None = None, *more: str) -> None:
            target("add", name, "--host", "127.0.0.1", "--port", str(info["port"]), "--user", info["user"],
                   "--host-key", pin or info["host_key_sha256"], *more)

        def desk(name: str, *more: str) -> None:
            target("add", name, "--kind", "vnc", "--host", "127.0.0.1", "--port", str(vnc["port"]), *more)

        ssh("lab-vm", sshd)
        ssh("no-sftp", bare)
        ssh("other-key", sshd, bare["host_key_sha256"])
        # The same sshd by a name whose principal it doesn't list.
        ssh("other-name", sshd)
        desk("desk-none")
        desk("desk", "--files-via", "lab-vm")
        desk("desk-bare", "--files-via", "no-sftp")
        desk("desk-key", "--files-via", "other-key")
        api = F.Api(node)

        def opened(name: str) -> tuple[subprocess.Popen, F.Files]:
            """A person's desktop on NAME, held open, and its files."""
            p = subprocess.Popen([F.SALSA_DEV, "probe", "desktop", "--url", K.swp(node.port), "--insecure",
                                  "--target", name, "--hold-ms", "3600000"], stdout=subprocess.DEVNULL,
                                 stderr=(w / f"{name}.log").open("w"), stdin=subprocess.DEVNULL, start_new_session=True)
            procs.append(p)
            found: list[str] = []

            def there():
                found[:] = [s["id"] for s in api.json("GET", "/live-sessions")["items"] if s["target"] == name]
                return found
            wait_for(20, f"{name}'s session open", there)
            return p, F.Files(api, found[0])

        def way(files: F.Files) -> dict:
            ways = api.json("GET", f"{files.at}/files")["ways"]
            return next((way for way in ways if way["way"] == "folder"), {})

        def folder(files: F.Files, want: tuple = (200,)) -> dict:
            return api.json("GET", f"{files.at}/folder", want=want)

        # 1. Nothing named.
        p, files = opened("desk-none")
        if (way(files).get("ready"), way(files).get("why_not")) != (False, "needs_setup"):
            raise Fail(f"a desktop with no SSH target for its files: {way(files)}")
        folder(files, want=(409,))
        stop(p)
        print("ok: a desktop that names no SSH target has no folders, and says needs_setup")

        # 2. Small, odd and a byte more than a part, both ways.
        desktop, files = opened("desk")
        if (way(files).get("ready"), way(files).get("upload"), way(files).get("download")) != (True, True, True):
            raise Fail(f"the folder way isn't ready: {way(files)}")
        listed = folder(files)
        if Path(listed["path"]).resolve() != home.resolve():
            raise Fail(f"browsing starts in {listed['path']}, not {home}")
        # sshd takes certificates for the principal lab-vm/USER alone.
        logins = [line for line in Path(sshd["log_file"]).read_text().splitlines() if "Accepted publickey " in line]
        if len(logins) != 1 or " ED25519-CERT " not in logins[0]:
            raise Fail(f"lab-vm's logins: {logins}")
        part = api.json("GET", f"{files.at}/files")["part_bytes"]
        sample = b"".join(F.block(i) for i in range(part // MB + 2))
        for name, size in [("empty.bin", 0), ("one.bin", 1), ("part.bin", part + 1),
                           ("Übung 'eins' \"zwei\" 日本語.txt", 70_000)]:
            data = sample[:size]
            said = files.upload(name, data)
            there = home / name
            if not there.is_file() or there.read_bytes() != data or said["sha256"] != F.sha(data):
                raise Fail(f"{name} isn't what was uploaded: {json.dumps(said)[:400]}")
            if files.download(str(there)) != data:
                raise Fail(f"{name} isn't what was downloaded")
        names = sorted(p.name for p in home.iterdir() if not p.name.startswith("."))
        if len(names) != 4:
            raise Fail(f"more than the four files are there: {names}")
        print(f"ok: over lab-vm's SFTP, 0 bytes, 1 byte, {part + 1} bytes and an odd name went up and down with "
              "the same SHA-256")

        # 3. The big one, made as it goes.
        size = args.mb * MB
        pids = [pid for pid, _ in C.session_processes(node.proc.pid)]
        before = {pid: F.peak_mb([pid]) for pid in pids}
        t = files.start(direction="upload", files=[{"name": "big.bin", "size": size}])
        want, buffer, at, made, began = hashlib.sha256(), b"", 0, 0, time.monotonic()
        while at < size:
            while len(buffer) < part and made < args.mb:
                piece = F.block(made)
                want.update(piece)
                buffer += piece
                made += 1
            step, buffer = buffer[:part], buffer[part:]
            files.part(t["id"], at, step)
            at += len(step)
        said = files.ended(t["id"])["files"][0]
        up = time.monotonic() - began
        if not said["sha256"] == want.hexdigest() == F.file_sha(home / "big.bin"):
            raise Fail(f"the {args.mb} MB upload isn't what was sent: {said}")
        began, got, n = time.monotonic(), hashlib.sha256(), 0
        c, r = api.open("GET", files.url(str(home / "big.bin")))
        with closing(c):
            while piece := r.read(MB):
                n += len(piece)
                got.update(piece)
        down = time.monotonic() - began
        if (n, got.hexdigest()) != (size, want.hexdigest()):
            raise Fail(f"the {args.mb} MB download isn't the file: {n} bytes")
        grew = max(F.peak_mb([pid]) - before[pid] for pid in pids)
        if grew >= 64:
            raise Fail(f"a process of the node grew by {grew:.0f} MB with the {args.mb} MB file")
        (home / "big.bin").unlink()
        print(f"ok: {args.mb} MB up at {args.mb / up:.0f} MB/s and down at {args.mb / down:.0f} MB/s; no process "
              f"of the node grew by more than {max(grew, 0):.0f} MB")

        # 4. Closed on the SSH target, then taken off, while it is open.
        ssh("lab-vm", sshd, None, "--files", "download", "--replace")
        if (way(files).get("upload"), way(files).get("download")) != (False, True):
            raise Fail(f"uploads closed on the SSH target alone: {way(files)}")
        ssh("lab-vm", sshd, None, "--files", "off", "--replace")
        if (way(files).get("ready"), way(files).get("why_not")) != (False, "via_off"):
            raise Fail(f"files turned off on the SSH target alone: {way(files)}")
        folder(files, want=(403,))
        ssh("lab-vm", sshd, None, "--replace")
        said = target("remove", "lab-vm", want=1)
        if "lab-vm moves the files of desk" not in said:
            raise Fail(f"removing the SSH target a desktop names said {said!r}")
        desk("desk", "--replace")
        wait_for(40, "the connection for files ended by itself",
                 lambda: "was changed by an admin" in node.log.read_text(errors="replace"))
        wait_for(5, "the folders need setting up again", lambda: way(files).get("why_not") == "needs_setup")
        folder(files, want=(409,))
        target("remove", "lab-vm")
        if desktop.poll() is not None:
            raise Fail(f"the desktop ended with its connection for files: {(w / 'desk.log').read_text()[-800:]}")
        stop(desktop)
        print("ok: an SSH target in use isn't removed; taken off the desktop, its connection ends by itself; "
              "its own files setting counts too")

        # Each file that went either way is marked in the desktop's recording.
        session = files.at.rsplit("/", 1)[1]
        api.json("POST", f"/admin/live-sessions/{session}/end", {}, want=(204,))
        marks: list[dict] = []

        def complete():
            p = run(F.SALSA, "recording", "export", session, "--format", "jsonl", "--state-dir", str(state),
                    check=False)
            records = [json.loads(line) for line in p.stdout.splitlines()]
            marks[:] = [r for r in records if r.get("event") == "file"]
            return records and records[-1].get("end", {}).get("state") == "complete"
        wait_for(20, "the desktop's recording whole", complete)
        ways = sorted((m["way"], m["direction"], m["outcome"]) for m in marks)
        if ways != [("folder", d, "done") for d in ("download", "upload") for _ in range(5)]:
            raise Fail(f"the recording's file marks: {marks}")
        print("ok: the desktop's recording marks each of the ten transfers")

        # 5. A wrong key, and no SFTP.
        desk("desk-other", "--files-via", "other-name")
        for name, words in [("desk-key", "host key"), ("desk-bare", "SFTP"), ("desk-other", "refused")]:
            p, files = opened(name)
            said = folder(files, want=(409, 422, 502, 503))
            if words.lower() not in json.dumps(said).lower():
                raise Fail(f"{name}: its folder said {said}")
            now = (said["code"], way(files)["why_not"])
            if name == "desk-other" and now != ("precondition_failed", "login_refused"):
                raise Fail(f"{name}: a refused login said {said}, {way(files)}")
            if p.poll() is not None:
                raise Fail(f"{name} ended with its connection for files")
            stop(p)
        print("ok: a host key that isn't the pinned one, an sshd with no SFTP and a refused login are "
              "said, and the desktop goes on")
        status = 0
    except Fail as e:
        print(f"FAIL: {e}")
        if node:
            print(f"--- the node's log:\n{node.tail()}")
    finally:
        for p in reversed(procs):
            stop(p)
        if node:
            node.kill(signal.SIGTERM)
        if status == 0:
            shutil.rmtree(w, ignore_errors=True)
    return status


if __name__ == "__main__":
    sys.exit(main())
