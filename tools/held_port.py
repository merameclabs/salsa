#!/usr/bin/env python3
"""A port for salsa serve, held from its pick until the server takes it over.

A check that names a server's port before the server starts (its public URL, an IdP's redirect
URI, a config) picks the port first. A port picked and let go can be taken by any bind before the
server's own, and the server then fails to start; one held can't be. salsa serve takes the sockets
as a service manager passes them (systemd's socket activation, LISTEN_FDS and LISTEN_PID:
crates/salsa-supervisor/src/activation.rs), so it never binds the port itself.

    held_port.py hold --watch PID [--addr ADDR]
        Binds a TCP socket and a UDP socket on one port of ADDR (127.0.0.1), below the kernel's ephemeral
        range (so that no connection's source port takes it), prints the port, and holds both in
        the background until `exec --port` takes them, or PID exits. The TCP socket doesn't listen
        yet: a connection to the port is refused, as to a free one, and no other bind can take it.
    held_port.py exec --port PORT [--unheld-ok] -- CMD...
        Takes the sockets held for PORT and runs CMD with them as fds 3 (TCP, listening now) and 4
        (UDP), with LISTEN_FDS=2 and LISTEN_PID its own pid: CMD is exec'd, so its pid is this
        process's. When nothing holds PORT, it fails; with --unheld-ok it runs CMD as it is (a
        restart on the port the last server had, which held it until it exited).
    held_port.py exec --fd TCP --fd UDP -- CMD...
        The same, with two sockets this process inherited (HeldPort.popen's way).

From Python: `held = hold()`, then `held.port`, and `held.popen(cmd, **popen_args)` for the
server: its first start takes the sockets; a later one (a restart) binds the port itself. For a
program that can't take sockets (an `ssh -L`, a server that binds the port it is given): `pick()`
is a port below the ephemeral range, let go, and `listening_by(pid, port)` whether it is that
program's own listener; a start whose bind was refused is made again on another.

A holder answers on the abstract UNIX socket `salsa-held-port/PORT` (unique, since the holder has
the port), and only to a process of its own user; `exec` takes sockets only from a holder of its
own user.
"""

import argparse
import fcntl
import os
import random
import selectors
import socket
import struct
import subprocess
import sys
from pathlib import Path

BACKLOG = 1024  # salsa serve's own listener's (crates/salsa-supervisor/src/lib.rs, BACKLOG)
TRIES = 200


def _name(port: int) -> bytes:
    return f"\0salsa-held-port/{port}".encode()


class HeldPort:
    """A TCP socket (bound, not listening) and a UDP socket on one port of `addr`."""

    tcp: socket.socket | None
    udp: socket.socket | None

    def __init__(self, addr: str = "127.0.0.1") -> None:
        addr = addr.strip("[]")
        family = socket.AF_INET6 if ":" in addr else socket.AF_INET
        try:
            with open("/proc/sys/net/ipv4/ip_local_port_range") as f:
                low = int(f.read().split()[0])
        except (OSError, ValueError):
            low = 0
        candidates = [random.randrange(20000, low) for _ in range(TRIES)] if low > 21000 else []
        for port in candidates + [0] * TRIES:
            tcp = socket.socket(family, socket.SOCK_STREAM)
            udp = socket.socket(family, socket.SOCK_DGRAM)
            try:
                # No SO_REUSEADDR: no other socket can bind the port while this one has it.
                tcp.bind((addr, port))
                udp.bind(tcp.getsockname())
            except OSError:
                tcp.close()
                udp.close()
                continue
            self.tcp, self.udp = tcp, udp
            self.port: int = tcp.getsockname()[1]
            return
        raise SystemExit(f"held_port: no port on {addr} is free for TCP and UDP both")

    def popen(self, cmd: list[str], **kwargs) -> subprocess.Popen:
        """Starts CMD on the sockets (LISTEN_FDS), and lets them go: a later call starts CMD as
        it is, to bind the port itself."""
        if self.tcp is None or self.udp is None:
            return subprocess.Popen(cmd, **kwargs)
        fds = (self.tcp.fileno(), self.udp.fileno())
        argv = [sys.executable, "-I", os.path.abspath(__file__), "exec",
                "--fd", str(fds[0]), "--fd", str(fds[1]), "--", *cmd]
        kwargs["pass_fds"] = tuple(kwargs.get("pass_fds", ())) + fds
        try:
            return subprocess.Popen(argv, **kwargs)
        finally:
            self.close()

    def close(self) -> None:
        for s in (self.tcp, self.udp):
            if s is not None:
                s.close()
        self.tcp = self.udp = None


def hold(addr: str = "127.0.0.1") -> HeldPort:
    return HeldPort(addr)


def pick(addr: str = "127.0.0.1") -> int:
    """A port of ADDR free when picked, below the ephemeral range (no connection's source port
    takes it), and let go: for a program that binds the port it is told, whose start is made
    again on another port when the bind is refused for the address being in use."""
    held = hold(addr)
    held.close()
    return held.port


def listening_by(pid: int, port: int) -> bool:
    """Whether process PID itself has a TCP socket listening on PORT (IPv4 or IPv6): the inodes of
    /proc/net/tcp's listeners on PORT against /proc/PID/fd's sockets, as the Rust testenvs'
    `listening_by` (crates/salsa-devkit/src/testenv.rs). For a server that binds a port it was told
    after its pick: that the port answers says only that someone listens there."""
    inodes = set()
    for table in ("tcp", "tcp6"):
        try:
            rows = Path(f"/proc/net/{table}").read_text().splitlines()[1:]
        except OSError:
            continue
        for row in rows:
            f = row.split()
            if len(f) > 9 and f[3] == "0A" and int(f[1].rsplit(":", 1)[1], 16) == port:  # 0A: LISTEN
                inodes.add(f"socket:[{f[9]}]")
    if not inodes:
        return False
    try:
        fds = os.listdir(f"/proc/{pid}/fd")
    except OSError:
        return False
    for fd in fds:
        try:
            if os.readlink(f"/proc/{pid}/fd/{fd}") in inodes:
                return True
        except OSError:
            continue
    return False


def _serve(held: HeldPort, watch: int) -> None:
    """The background holder: hands the sockets to the first process of this user that asks,
    then exits; exits too when `watch` does."""
    assert held.tcp is not None and held.udp is not None
    tcp, udp = held.tcp, held.udp
    rendezvous = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    rendezvous.bind(_name(held.port))
    rendezvous.listen(4)
    pidfd = os.pidfd_open(watch)
    if os.fork():
        print(held.port, flush=True)
        os._exit(0)
    null = os.open(os.devnull, os.O_RDWR)
    for fd in (0, 1, 2):
        os.dup2(null, fd)
    os.close(null)
    sel = selectors.DefaultSelector()
    sel.register(rendezvous, selectors.EVENT_READ, "ask")
    sel.register(pidfd, selectors.EVENT_READ, "gone")
    uid = os.getuid()
    while True:
        for key, _ in sel.select():
            if key.data == "gone":
                return
            conn, _ = rendezvous.accept()
            with conn:
                if _peer_uid(conn) != uid:
                    continue
                socket.send_fds(conn, [b"held"], [tcp.fileno(), udp.fileno()])
                return


def _peer_uid(conn: socket.socket) -> int:
    cred = conn.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, struct.calcsize("3i"))
    return struct.unpack("3i", cred)[1]


def _take(port: int) -> list[int] | None:
    """The sockets the holder of PORT hands over, or None when nothing holds it."""
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as conn:
        try:
            conn.connect(_name(port))
        except (ConnectionRefusedError, FileNotFoundError):
            return None
        # The name is abstract, so any user may bind it while nothing holds the port: take
        # sockets only from a holder of this user, as the holder hands them only to one.
        if _peer_uid(conn) != os.getuid():
            raise SystemExit(f"held_port: the holder of port {port} isn't this user's")
        msg, fds, _, _ = socket.recv_fds(conn, 16, 2)
    if msg != b"held" or len(fds) != 2:
        raise SystemExit(f"held_port: the holder of port {port} handed over {len(fds)} fds")
    return fds


def _exec(fds: list[int], cmd: list[str]) -> None:
    # Out of the way first, so that the copies at 3 and 4 overwrite neither.
    high = [fcntl.fcntl(fd, fcntl.F_DUPFD_CLOEXEC, 10) for fd in fds]
    for fd in fds:
        os.close(fd)
    for i, fd in enumerate(high):
        os.dup2(fd, 3 + i)  # inheritable
        os.close(fd)
    tcp = socket.socket(fileno=3)
    # As salsa serve's own listener: a restart's bind on the port isn't refused for the
    # connections this one leaves in TIME_WAIT, which take the listener's setting. Not before
    # now: while it is held, no other socket can bind the port, SO_REUSEADDR or not.
    tcp.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    tcp.listen(BACKLOG)
    tcp.detach()
    os.environ["LISTEN_FDS"] = str(len(fds))
    os.environ["LISTEN_PID"] = str(os.getpid())
    os.environ.pop("LISTEN_FDNAMES", None)
    try:
        os.execvp(cmd[0], cmd)
    except OSError as e:
        raise SystemExit(f"held_port: {cmd[0]}: {e}")


def main() -> None:
    p = argparse.ArgumentParser(description=(__doc__ or "").split("\n\n")[0])
    sub = p.add_subparsers(dest="command", required=True)
    h = sub.add_parser("hold")
    h.add_argument("--watch", type=int, required=True, help="the pid whose exit lets the port go")
    h.add_argument("--addr", default="127.0.0.1", help="the address to bind (127.0.0.1)")
    e = sub.add_parser("exec")
    e.add_argument("--port", type=int)
    e.add_argument("--unheld-ok", action="store_true")
    e.add_argument("--fd", type=int, action="append", default=[])
    e.add_argument("cmd", nargs=argparse.REMAINDER)
    a = p.parse_args()
    if a.command == "hold":
        _serve(hold(a.addr), a.watch)
        return
    cmd = a.cmd[1:] if a.cmd[:1] == ["--"] else a.cmd
    if not cmd or (a.port is None) == (not a.fd):
        p.error("exec takes --port PORT or --fd TCP --fd UDP, then -- CMD...")
    fds = a.fd if a.fd else _take(a.port)
    if fds is None:
        if not a.unheld_ok:
            raise SystemExit(f"held_port: nothing holds port {a.port}: take it from `held_port.py hold` "
                             "(the checks' held_port)")
        os.execvp(cmd[0], cmd)
    _exec(fds, cmd)


if __name__ == "__main__":
    main()
