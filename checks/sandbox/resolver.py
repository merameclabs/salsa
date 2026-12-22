#!/usr/bin/env python3
"""The edge and the dialer resolve names after `/etc/resolv.conf`'s file is written anew, black-box.

Two stages, each a line of its own in checks/sandbox/gate.sh: `rewritten` (the profiles, a few
tenths of a second) and `replaced` (a real `salsa serve` restarting, which waits out
RESTART_MIN: about 10 s, so it is a deep line, run before a merge only for a change to its own
files: `merge_paths` in tools/checks/gates.toml).

Found on a real deployment: systemd-resolved restarted (an unattended upgrade) and wrote
`/run/systemd/resolve/stub-resolv.conf` anew, a new file renamed over the old. A Landlock rule holds
the file it was made on, so the edge's rule on the old file granted nothing after, glibc couldn't
read `resolv.conf`, and every name lookup failed until Salsa restarted. The rule is now on the
resolver's directory beneath /run (`salsa_sandbox::resolver_rule`).

In a user, mount and network namespace of its own (util-linux's unshare, `SALSA_UNSHARE`), with
tmpfs over /run and /etc: `/etc/resolv.conf` is a link to `/run/resolve/stub-resolv.conf`, as on
Ubuntu, and a DNS server on 127.0.0.53 (not 127.0.0.1, which glibc asks when it can't read
`resolv.conf`) answers one name. For the edge and the dialer, `salsa-dev sandbox PROCESS` applies
the process's own profile (`--describe`: its rule is on `/run/resolve`, and none on /run or /etc),
then `resolve` looks the name up: it answers; a new `stub-resolv.conf` is renamed over the old; the
same process looks it up again, and it still answers. And the profile grants no more than the
resolver needs: a file beside the resolver's directory in /run, and one in /etc, are refused.

`replaced`: where `/etc/resolv.conf` is a plain file in /etc (NetworkManager on RHEL's kin, Debian 11's
dhclient-script), the rule stays on the file, and a process sandboxed before a rename can't read
the new one: the supervisor starts its tree again instead (resolver-replaced). Under a real
`salsa serve --dev`, whose ssh target's host and SIEM's host are names only the DNS server knows,
an agent's shell on the target works (the dialer resolved it) and the edge asks for the SIEM's
name; a new `resolv.conf` is renamed over the old, as a DHCP lease's renewal does; the edge, the
dialer and the keys process are started again (new pids, one startup line), an agent's shell in a
new session works again, and the new edge asks for the SIEM's name again.

Every wait has a deadline. It prints `ok: …` lines, or `FAIL: …` and exits 1.
"""

from __future__ import annotations

import ctypes
import json
import os
import pwd
import select
import signal
import socket
import subprocess
import sys
import threading
import time

STUB_DIR = "/run/resolve"
STUB = f"{STUB_DIR}/stub-resolv.conf"
NAMESERVER = "127.0.0.53"
NAME = "salsa-resolver-check.example"
ANSWER = "192.0.2.7"
# The serve stage's names: the ssh target's host, which the dialer resolves, and the SIEM's, which
# the edge does.
TARGET = "salsa-resolver-target.example"
SIEM = "salsa-resolver-siem.example"
ANSWERS = {NAME: ANSWER, TARGET: "127.0.0.1", SIEM: "127.0.0.1"}
# Every question for one of ANSWERS' names: (time.monotonic(), name).
QUERIES: list[tuple[float, str]] = []
# salsa serve's (salsa_supervisor::RESOLVER_RESTART_MIN, RESOLVER_POLL): the least time from its
# start to a restart for the resolver's files, and how often it looks.
RESTART_MIN, POLL = 10, 2
STAGES = ("rewritten", "replaced")


def fail(msg: str) -> None:
    print(f"FAIL: {msg}", flush=True)
    sys.exit(1)


def outside(stage: str) -> None:
    unshare = os.environ.get("SALSA_UNSHARE", "")
    if not os.access(unshare, os.X_OK):
        fail(f"SALSA_UNSHARE ({unshare!r}) isn't an executable unshare (the dev shell sets it)")
    dev = os.environ.get("SALSA_DEV_BIN", "")
    if not os.access(dev, os.X_OK):
        fail(f"SALSA_DEV_BIN ({dev!r}) isn't an executable salsa-dev")
    if not os.access(os.environ.get("SALSA_BIN", ""), os.X_OK):
        fail(f"SALSA_BIN ({os.environ.get('SALSA_BIN')!r}) isn't an executable salsa")
    # This user, with its capabilities in the namespace kept (mounts, lo, port 53): the serve
    # stage's sshd runs as a user, not as root, which would need its own.
    os.execv(unshare, [unshare, "--map-current-user", "--keep-caps", "--mount", "--net", "--propagation", "private",
                       sys.executable, "-I", os.path.abspath(__file__), stage, "--inside"])


def mount_tmpfs(where: str) -> None:
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.mount(b"tmpfs", where.encode(), b"tmpfs", 0, None) != 0:
        fail(f"mounting a tmpfs on {where}: {os.strerror(ctypes.get_errno())}")


def answer_dns(sock: socket.socket) -> None:
    """ANSWERS' address for an A query of its name; no address (NOERROR) for any other question.
    Each question for one of ANSWERS' names goes to QUERIES."""
    while True:
        try:
            query, peer = sock.recvfrom(512)
        except OSError:
            return
        if len(query) < 12:
            continue
        end, labels = 12, []
        while end < len(query) and query[end] != 0:
            n = query[end]
            labels.append(query[end + 1:end + 1 + n].decode(errors="replace"))
            end += 1 + n
        end += 5
        if end > len(query):
            continue
        kind = int.from_bytes(query[end - 4:end - 2], "big")
        name = ".".join(labels).lower()
        if name in ANSWERS:
            QUERIES.append((time.monotonic(), name))
        found = name in ANSWERS and kind == 1
        reply = query[:2] + b"\x81\x80" + b"\x00\x01" + (b"\x00\x01" if found else b"\x00\x00")
        reply += b"\x00\x00\x00\x00" + query[12:end]
        if found:
            reply += b"\xc0\x0c\x00\x01\x00\x01\x00\x00\x00\x00\x00\x04" + socket.inet_aton(ANSWERS[name])
        sock.sendto(reply, peer)


def write(path: str, text: str) -> None:
    with open(path, "w") as f:
        f.write(text)


def readline(stream, deadline: float, what: str) -> str:
    if not select.select([stream], [], [], max(0.0, deadline - time.monotonic()))[0]:
        fail(f"no {what} within its deadline")
    return stream.readline().decode(errors="replace")


def probe(dev: str, state: str, process: str, *args: str) -> dict:
    out = subprocess.run([dev, "sandbox", process, "--state-dir", state, *args],
                         capture_output=True, stdin=subprocess.DEVNULL, timeout=10)
    if out.returncode != 0:
        fail(f"salsa-dev sandbox {process} {' '.join(args)} exited {out.returncode}: {out.stderr[-400:]!r}")
    return json.loads(out.stdout)


def resolves_across_the_rename(dev: str, state: str, process: str) -> None:
    write(STUB, f"nameserver {NAMESERVER}\n")
    described = probe(dev, state, process, "--describe")["description"]
    if f"landlock rule read-file {STUB_DIR}\n" not in described:
        fail(f"the {process}'s profile has no read rule on {STUB_DIR}: {described}")
    for wide in ("/run", "/etc"):
        if f" {wide}\n" in described:
            fail(f"the {process}'s profile has a rule on {wide} itself: {described}")

    p = subprocess.Popen([dev, "sandbox", process, "--state-dir", state, "resolve", NAME],
                         stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    assert p.stdin and p.stderr
    try:
        deadline = time.monotonic() + 10
        line = readline(p.stderr, deadline, f"first lookup from the sandboxed {process}")
        if line.strip() != f"resolve: lookup 1 answered {ANSWER}":
            fail(f"the sandboxed {process}'s first lookup: {line!r}")
        # systemd-resolved's start: a new file, renamed over the old.
        new = f"{STUB_DIR}/.stub-resolv.conf.new"
        write(new, f"# written anew\nnameserver {NAMESERVER}\n")
        os.rename(new, STUB)
        p.stdin.write(b"again\n")
        p.stdin.close()
        line = readline(p.stderr, deadline, f"second lookup from the sandboxed {process}")
        if line.strip() != f"resolve: lookup 2 answered {ANSWER}":
            fail(f"the sandboxed {process} didn't resolve after resolv.conf's file was replaced: {line!r}"
                 f" {p.stderr.read()[-400:]!r}")
        out, _ = p.communicate(timeout=max(0.1, deadline - time.monotonic()))
    finally:
        if p.poll() is None:
            p.kill()
            p.wait()
    result = json.loads(out)
    if not (result["ok"] and result["status"] == 2 and result["op"] == "resolve"):
        fail(f"the sandboxed {process}'s resolve: {result}")
    print(f"ok: the sandboxed {process} resolves after resolv.conf's file is replaced", flush=True)

    if not probe(dev, state, process, "read", "/etc/resolv.conf")["ok"]:
        fail(f"the sandboxed {process} can't read the replaced /etc/resolv.conf")
    for refused in ("/run/beside.conf", "/etc/secret.conf"):
        got = probe(dev, state, process, "read", refused)
        if got["ok"] or got["errno"] != "EACCES":
            fail(f"the sandboxed {process} read {refused}, beside the resolver's files: {got}")
    print(f"ok: the {process}'s profile grants nothing beside the resolver's files", flush=True)


def wait_for(seconds: float, what: str, test) -> None:
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if test():
            return
        time.sleep(0.1)
    fail(f"{what}: not within {seconds:g} s")


def children(pid: int) -> dict[str, int]:
    """PID's children by their first argument after the program's (`edge`, `dialer`, `keys`)."""
    found = {}
    for task in os.listdir(f"/proc/{pid}/task"):
        with open(f"/proc/{pid}/task/{task}/children") as f:
            for child in f.read().split():
                with open(f"/proc/{child}/cmdline", "rb") as c:
                    args = c.read().split(b"\0")
                if len(args) > 1:
                    found[args[1].decode(errors="replace")] = int(child)
    return found


def restarts_when_a_plain_resolv_conf_is_renamed_over(dev: str, salsa: str, scratch: str) -> None:
    """A plain /etc/resolv.conf, as a DHCP client or NetworkManager without a resolver of its own
    keeps it, renamed over while a real `salsa serve` runs: no rule beneath /etc lets the running
    edge and dialer read the new file, so the supervisor starts them again, and they resolve."""
    os.unlink("/etc/resolv.conf")
    plain = f"nameserver {NAMESERVER}\noptions timeout:1 attempts:1\n"
    write("/etc/resolv.conf", plain)
    for process in ("edge", "dialer"):
        described = probe(dev, os.path.join(scratch, f"resolver-{process}-state"), process,
                          "--describe")["description"]
        if "landlock rule read-file /etc/resolv.conf\n" not in described or " /etc\n" in described:
            fail(f"the {process}'s profile for a plain /etc/resolv.conf: {described}")

    w = os.path.join(scratch, "resolver-serve")
    state = os.path.join(w, "state")
    os.makedirs(state, mode=0o700)
    ca = subprocess.run([salsa, "ca", "show", "--state-dir", state], capture_output=True, text=True, timeout=30)
    if ca.returncode != 0:
        fail(f"salsa ca show: {ca.stderr[-400:]}")
    write(os.path.join(w, "user-ca.pub"), ca.stdout)
    procs: list[subprocess.Popen] = []
    log_path = os.path.join(w, "serve.log")
    try:
        sshd = subprocess.Popen([dev, "testenv", "sshd", "--json", "--user-ca", os.path.join(w, "user-ca.pub"),
                                 "--target", "dev-ssh"], stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                stdin=subprocess.DEVNULL, start_new_session=True)
        procs.append(sshd)
        line = readline(sshd.stdout, time.monotonic() + 30, "testenv sshd's line")
        if not line:
            fail(f"salsa-dev testenv sshd exited {sshd.wait()}: {sshd.stderr.read()[-600:]!r}")
        info = json.loads(line)
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            closed = s.getsockname()[1]
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            port = s.getsockname()[1]
        config = os.path.join(w, "salsa.toml")
        write(config, f"[[target]]\nname = \"dev-ssh\"\nkind = \"ssh\"\nhost = \"{TARGET}\"\n"
                      f"port = {info['port']}\nuser = {json.dumps(info['user'])}\n"
                      f"host_key_sha256 = {json.dumps(info['host_key_sha256'])}\n\n"
                      f"[siem]\nhost = \"{SIEM}\"\nport = {closed}\n")
        with open(log_path, "ab") as log:
            serve = subprocess.Popen([salsa, "serve", "--dev", "--listen", f"127.0.0.1:{port}", "--state-dir", state,
                                      "--config", config, "--webtransport", "off"],
                                     stdout=log, stderr=log, stdin=subprocess.DEVNULL, start_new_session=True)
        procs.append(serve)
        started = time.monotonic()

        def logged(line: str) -> bool:
            if serve.poll() is not None:
                fail(f"salsa serve exited {serve.returncode}: {tail()}")
            with open(log_path, errors="replace") as f:
                return line in f.read()

        def tail() -> str:
            with open(log_path, errors="replace") as f:
                return f.read()[-2000:]

        def shell(when: str) -> None:
            """An agent's command in a session of its own (a key of its own: none is reused), so
            that the dialer resolves the target's host for it."""
            p = subprocess.run([dev, "mcp", "call", "--dev", "--state-dir", state, "--insecure", "--open", "dev-ssh",
                                "--open-key", f"resolver-{when}", "shell_run", json.dumps({"cmd": "printf RESOLVED"})],
                               capture_output=True, text=True, timeout=60)
            out = json.loads(p.stdout) if p.returncode == 0 and p.stdout.strip() else {}
            if out.get("isError") or out.get("structuredContent", {}).get("head") != "RESOLVED":
                fail(f"an agent's shell on dev-ssh (host {TARGET}) {when} the rename: exit {p.returncode},"
                     f" {(p.stdout or p.stderr)[-600:]} {tail()}")

        def asked(name: str, since: float) -> bool:
            return any(t > since and n == name for t, n in QUERIES)

        wait_for(60, "salsa serve's startup line", lambda: logged('"event":"listening"'))
        shell("before")
        print(f"ok: the dialer resolves {TARGET}, the ssh target's host, under salsa serve", flush=True)
        wait_for(10, f"the edge's lookup of {SIEM}, the SIEM's host", lambda: asked(SIEM, started))
        print(f"ok: the edge resolves {SIEM}, the SIEM's host, under salsa serve", flush=True)
        before = children(serve.pid)

        # A DHCP lease's renewal, as Debian 11's dhclient-script and NetworkManager write: a new
        # file renamed over the old, its text the same.
        new = "/etc/resolv.conf.dhclient-new"
        write(new, plain)
        os.rename(new, "/etc/resolv.conf")
        renamed = time.monotonic() + 0.2
        wait_for(max(0.0, started + RESTART_MIN - time.monotonic()) + POLL + 30,
                 "salsa serve's edge, dialer and keys process started again",
                 lambda: logged("the edge, the dialer and the keys process started again"))
        after = children(serve.pid)
        for process in ("edge", "dialer", "keys"):
            if process not in after or after.get(process) == before.get(process):
                fail(f"the {process} wasn't started again: before {before}, after {after}")
        shell("after")
        print(f"ok: after a plain /etc/resolv.conf is renamed over, salsa serve starts its edge and dialer"
              f" again ({time.monotonic() - renamed:.1f} s), and the dialer resolves {TARGET}", flush=True)
        wait_for(10, f"the new edge's lookup of {SIEM}", lambda: asked(SIEM, renamed))
        print(f"ok: the new edge resolves {SIEM}", flush=True)
        with open(log_path, errors="replace") as f:
            if f.read().count('"event":"listening"') != 1:
                fail(f"salsa serve printed its startup line again: {tail()}")
    finally:
        for p in reversed(procs):
            if p.poll() is None:
                try:
                    os.killpg(p.pid, signal.SIGTERM)
                    p.wait(timeout=5)
                except (ProcessLookupError, subprocess.TimeoutExpired):
                    os.killpg(p.pid, signal.SIGKILL)
                    p.wait()


def inside(stage: str) -> None:
    dev = os.environ["SALSA_DEV_BIN"]
    scratch = os.environ.get("GATE_TMP") or os.environ.get("TMPDIR") or "/tmp"
    me = pwd.getpwuid(os.getuid())
    for where in ("/run", "/etc"):
        mount_tmpfs(where)
    os.mkdir(STUB_DIR)
    os.symlink(STUB, "/etc/resolv.conf")
    write("/etc/nsswitch.conf", "hosts: files dns\n")
    write("/etc/hosts", "127.0.0.1 localhost\n")
    # Who this user is, for the serve stage's sshd.
    write("/etc/passwd", f"{me.pw_name}:x:{me.pw_uid}:{me.pw_gid}::{me.pw_dir}:/bin/sh\n")
    write("/etc/group", f"{me.pw_name}:x:{me.pw_gid}:\n")
    write("/run/beside.conf", "not the resolver's\n")
    write("/etc/secret.conf", "not the resolver's\n")
    up = subprocess.run(["ip", "link", "set", "lo", "up"], capture_output=True, timeout=10)
    if up.returncode != 0:
        fail(f"ip link set lo up: {up.stderr!r}")
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.bind((NAMESERVER, 53))
    threading.Thread(target=answer_dns, args=(sock,), daemon=True).start()
    for process in ("edge", "dialer"):
        state = os.path.join(scratch, f"resolver-{process}-state")
        os.makedirs(state, exist_ok=True)
        if stage == "rewritten":
            resolves_across_the_rename(dev, state, process)
    if stage == "replaced":
        restarts_when_a_plain_resolv_conf_is_renamed_over(dev, os.environ["SALSA_BIN"], scratch)


if __name__ == "__main__":
    args = sys.argv[1:]
    if not args or args[0] not in STAGES or args[1:] not in ([], ["--inside"]):
        fail(f"usage: resolver.py {'|'.join(STAGES)} (got {args})")
    inside(args[0]) if args[1:] == ["--inside"] else outside(args[0])
