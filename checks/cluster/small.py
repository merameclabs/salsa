#!/usr/bin/env python3
"""cluster.small: the small deployment stays one command.

Salsa grows to many nodes on Postgres (docs/design/reliability-and-scale.md, "Several nodes"), and
it stays simple to deploy small. This starts `salsa serve` as the quick start does, on a new state
directory, with no config at all (no `[store]`, no `[node]`), no `--join`, and an environment with
nothing of Postgres in it (no PG* variable, and a PATH without `postgres`, `initdb`, `pg_ctl` or
`psql`), then fails when it needs anything the cluster added:

- it doesn't start, or doesn't print the first-run link, or doesn't answer its URL;
- its store isn't `salsa.db` in its state directory (or it left a `store-path` naming another);
- a process of its tree isn't `salsa` itself (a database, a second server), or a second `salsa serve`;
- a process of its tree has a Unix socket of Postgres's (`.s.PGSQL.*`) or a TCP connection to a
  port other than its own, or listens on another;
- `salsa node list` shows other than one node (a join, a node waiting for one);
- it doesn't stop within 10 s of SIGTERM, with status 0.

    small.py [--keep DIR]

$SALSA_BIN is the `salsa` (the checks' release build), else this checkout's target/debug/salsa.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
# tools/held_port.py: salsa serve's port, held from the pick until the server takes it.
sys.path.insert(0, str(ROOT / "tools"))
import held_port

POSTGRES_PROGRAMS = ("postgres", "initdb", "pg_ctl", "psql")


def fail(why: str) -> None:
    raise SystemExit(f"cluster.small: FAILED: {why}")


def say(line: str) -> None:
    print(f"cluster.small: {line}", flush=True)


def clean_env(home: Path) -> dict[str, str]:
    """HOME of its own, and the PATH less every directory that has a program of Postgres's."""
    dirs = [d for d in os.environ.get("PATH", "").split(os.pathsep)
            if d and not any((Path(d) / p).exists() for p in POSTGRES_PROGRAMS)]
    env = {"HOME": str(home), "PATH": os.pathsep.join(dirs), "RUST_LOG": "info"}
    for p in POSTGRES_PROGRAMS:
        if shutil.which(p, path=env["PATH"]):
            fail(f"the PATH still has {p}")
    return env


def tree(root: int) -> list[int]:
    """ROOT and every process under it."""
    children: dict[int, list[int]] = {}
    for entry in os.listdir("/proc"):
        if not entry.isdigit():
            continue
        try:
            stat = Path(f"/proc/{entry}/stat").read_text()
        except OSError:
            continue
        ppid = int(stat[stat.rindex(")") + 2:].split()[1])
        children.setdefault(ppid, []).append(int(entry))
    out, todo = [], [root]
    while todo:
        pid = todo.pop()
        out.append(pid)
        todo += children.get(pid, [])
    return out


def argv_of(pid: int) -> list[str]:
    try:
        return Path(f"/proc/{pid}/cmdline").read_bytes().decode(errors="replace").split("\0")[:-1]
    except OSError:
        return []


def socket_inodes(pid: int) -> set[str]:
    """The socket inodes PID holds; none when its fds can't be read (a process that isn't dumpable)."""
    out = set()
    try:
        for fd in os.listdir(f"/proc/{pid}/fd"):
            try:
                m = re.fullmatch(r"socket:\[(\d+)\]", os.readlink(f"/proc/{pid}/fd/{fd}"))
            except OSError:
                continue
            if m:
                out.add(m.group(1))
    except OSError:
        pass
    return out


def tcp_sockets() -> dict[str, tuple[int, int, str]]:
    """inode → (local port, remote port, state) of every TCP socket (/proc/net/tcp, tcp6)."""
    out = {}
    for name in ("tcp", "tcp6"):
        try:
            lines = Path(f"/proc/net/{name}").read_text().splitlines()[1:]
        except OSError:
            continue
        for line in lines:
            f = line.split()
            out[f[9]] = (int(f[1].rsplit(":", 1)[1], 16), int(f[2].rsplit(":", 1)[1], 16), f[3])
    return out


def unix_paths() -> dict[str, str]:
    """inode → path of every Unix socket that has one (/proc/net/unix)."""
    out = {}
    for line in Path("/proc/net/unix").read_text().splitlines()[1:]:
        f = line.split()
        if len(f) >= 8:
            out[f[6]] = f[7]
    return out


def look(pid: int, bin_: Path, port: int) -> int:
    """Fails on a process or a socket of PID's tree that a one-server Salsa doesn't have; the count of processes."""
    pids = tree(pid)
    tcp, unix = tcp_sockets(), unix_paths()
    for p in pids:
        argv = argv_of(p)
        if not argv:
            continue  # gone meanwhile
        try:
            exe = Path(os.readlink(f"/proc/{p}/exe"))
        except OSError:
            exe = None  # not dumpable (the keys process): its argv says what it is
        if (exe is not None and exe.resolve() != bin_.resolve()) or Path(argv[0]).name != "salsa":
            fail(f"process {p} under salsa serve isn't salsa itself: {exe or argv[0]} ({' '.join(argv)[:200]})")
        if p != pid and argv[1:2] == ["serve"]:
            fail(f"a second salsa serve under the first: {' '.join(argv)[:200]}")
        for inode in socket_inodes(p):
            if inode in unix and ".s.PGSQL" in unix[inode]:
                fail(f"process {p} ({' '.join(argv[:2])}) has Postgres's socket {unix[inode]}")
            if inode in tcp:
                local, remote, state = tcp[inode]
                if state == "0A" and local != port:  # LISTEN
                    fail(f"process {p} ({' '.join(argv[:2])}) listens on TCP port {local} too")
                if state != "0A" and remote not in (0, port) and local != port:
                    fail(f"process {p} ({' '.join(argv[:2])}) has a TCP connection to port {remote}")
    return len(pids)


def main(argv: list[str]) -> int:
    keep = None
    if argv[:1] == ["--keep"] and len(argv) == 2:
        keep = Path(argv[1])
    elif argv:
        print(__doc__, file=sys.stderr)
        return 2
    bin_ = Path(os.environ.get("SALSA_BIN") or ROOT / "target/debug/salsa")
    if not bin_.is_file():
        fail(f"no {bin_}: 00.build.release builds it (or cargo build -p salsa)")
    work = Path(keep or tempfile.mkdtemp(prefix="cluster-small-", dir=os.environ.get("GATE_TMP") or None))
    work.mkdir(parents=True, exist_ok=True)
    state, home = work / "state", work / "home"
    home.mkdir(exist_ok=True)
    held = held_port.hold()  # its URL names the port: held until salsa serve takes it
    port = held.port
    url = f"http://localhost:{port}"
    env = clean_env(home)
    err = open(work / "serve.err", "wb")
    t0 = time.monotonic()
    # As the quick start starts it (tools/quick-start/quick-start.sh), less its config, which has
    # neither [store] nor [node] either.
    proc = held.popen([str(bin_), "serve", "--listen", f"127.0.0.1:{port}", "--public-url", url, "--state-dir", str(state)],
                            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=err, env=env, start_new_session=True)
    err.close()
    assert proc.stdout is not None
    code = None
    try:
        line = proc.stdout.readline().decode(errors="replace")
        try:
            event = json.loads(line)
        except ValueError:
            event = {}
        if event.get("event") != "listening":
            fail(f"salsa serve didn't start (exit {proc.poll()}): {line.strip()[:200]} "
                 f"{(work / 'serve.err').read_text(errors='replace')[-800:]}")
        say(f"salsa serve listens at {url} after {time.monotonic() - t0:.1f} s, pid {proc.pid}")
        deadline = time.monotonic() + 30
        while "first run: open http" not in (work / "serve.err").read_text(errors="replace"):
            if time.monotonic() > deadline or proc.poll() is not None:
                fail(f"no first-run link within 30 s: {(work / 'serve.err').read_text(errors='replace')[-800:]}")
            time.sleep(0.05)
        with urllib.request.urlopen(url + "/", timeout=10) as r:
            say(f"GET {url}/: {r.status}")
        n = look(proc.pid, bin_, port)
        say(f"{n} processes, every one salsa itself; no socket but its own port's")
        if (state / "store-path").exists():
            fail(f"{state / 'store-path'} names another store: {(state / 'store-path').read_text()[:200]}")
        if not (state / "salsa.db").is_file() or (state / "postgres").exists():
            fail(f"the store isn't {state / 'salsa.db'} alone: {sorted(p.name for p in state.iterdir())}")
        nodes = subprocess.run([str(bin_), "node", "list", "--state-dir", str(state)], capture_output=True, text=True, env=env)
        rows = [r for r in nodes.stdout.splitlines()[1:] if r.strip()]
        if nodes.returncode or len(rows) != 1:
            fail(f"salsa node list shows {len(rows)} nodes, not 1 (exit {nodes.returncode}): {nodes.stdout}{nodes.stderr}")
        say(f"one node, on {state / 'salsa.db'}: {rows[0].split()[0]}")
    finally:
        if proc.poll() is None:
            proc.send_signal(signal.SIGTERM)
        try:
            code = proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            os.killpg(proc.pid, signal.SIGKILL)
            proc.wait()
            code = None  # didn't stop
        if sys.exc_info()[0] is not None or code != 0:
            print(f"cluster.small: its state and log are kept: {work}", file=sys.stderr)
        elif not keep:
            shutil.rmtree(work, ignore_errors=True)
    if code is None:
        fail("salsa serve didn't stop within 10 s of SIGTERM")
    if code != 0:
        fail(f"salsa serve exited {code} on SIGTERM: {(work / 'serve.err').read_text(errors='replace')[-800:]}")
    say(f"passed: one salsa serve on SQLite, no config, no Postgres, no join, in {time.monotonic() - t0:.1f} s")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
