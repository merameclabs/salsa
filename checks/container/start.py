#!/usr/bin/env python3
"""The container image starts as a container starts: `container.start`.

    python3 -I checks/container/start.py IMAGE.tar.gz

It needs no Docker and no root: it does what a runtime does with the image, in
namespaces of its own (util-linux's unshare): it unpacks the file `docker load` takes (its
manifest.json, then each layer in order), finds the repository's LICENSE, NOTICE and
THIRD-PARTY-NOTICES in it (/usr/share/doc/salsa: Salsa's licence, whose work the image carries, and
the notices and texts of what the binary is built from) and, in licences/ there, the licence texts
of every library the image holds (each Nix store path and the CA certificates, named by its README
with where its source is; each text the repository's), gives the container a
network of its own (loopback, and
a gateway), a volume at the image's state directory (made as Docker makes a named volume: the
image's directory's mode), /proc and /dev, over a root it makes read-only, as the guide's
`docker run --read-only` does; then runs the image's entrypoint and command, as the image's user
(its uid and gid, in a user namespace of their own), with no new privileges and an empty bounding
set (`--security-opt no-new-privileges --cap-drop ALL`), with the image's environment and working
directory. A change that writes outside the volume fails here, then, not on a person's server:
salsa serve fails to start, or logs the write's EROFS, which fails the check. What it checks:

- **a start:** the image's TMPDIR is its volume (the root being read-only), the first-run line on
  stderr, at the image's own public URL (its environment's
  SALSA_PUBLIC_URL), `/version` answers the image's version, salsa serve runs as the image's
  user with no new privileges and no capability in its bounding set, and the image's health check
  (its command, in the container) passes;
- **the host alone:** plain HTTP is served to loopback, to the container's gateway, and to a
  connection from the container's own address (where rootless Podman's pasta brings the
  host's), and not to another address of its network (a connection from the network,
  as a port published on every address of the host brings it);
- **a stop:** SIGTERM ends it with status 0 within Docker's grace period (10 s);
- **a start on the same volume:** clean (no session an unclean shutdown left open, no spool's
  temporary file), with the first-run line again, given another public URL as `docker run -e
  SALSA_PUBLIC_URL=…` gives it, with the image's command: the link is at that
  URL, and the log says the setting came from the environment;
- **refusals at the start:** a volume the image's user can't write, and an https public URL with
  no [tls] (from the environment, which the refusal names), each exit at once with the reason.

Prints one line per step, with its milliseconds. Exits 1 on the first failure.
"""

from __future__ import annotations

import ctypes
import errno
import gzip
import json
import os
import re
import select
import shutil
import signal
import socket
import subprocess
import sys
import tarfile
import tempfile
import time

UNSHARE = "/usr/bin/unshare"
LIBC = ctypes.CDLL(None, use_errno=True)
PR_CAPBSET_DROP, PR_SET_NO_NEW_PRIVS = 24, 38
# What a write to the read-only root fails with (EROFS), as Rust's io::Error says it.
READ_ONLY = "Read-only file system (os error 30)"
# The container's network: its address, and a gateway that is also an address of its own, so a
# connection can come from it (as Docker's proxy's do from the bridge's gateway).
ADDR, GATEWAY, OTHER = "10.89.0.2", "10.89.0.1", "10.89.0.7"
DEADLINE = 30.0  # seconds a start or a stop may take before the check says it hangs
GRACE = 10.0  # docker stop's grace period


def fail(message: str) -> None:
    print(f"container.start: FAIL {message}", flush=True)
    sys.exit(1)


def step(name: str, started: float, detail: str = "") -> None:
    ms = (time.monotonic() - started) * 1000
    print(
        f"container.start: ok {name} ({ms:.0f} ms){' ' + detail if detail else ''}",
        flush=True,
    )


def unpack(image: str, root: str) -> dict:
    """Unpacks IMAGE into ROOT as `docker load` then a container's start would: the layers of its
    manifest.json in order. Returns the image's config."""
    with gzip.open(image, "rb") as gz, tarfile.open(fileobj=gz, mode="r:") as outer:
        manifest = json.load(outer.extractfile("manifest.json"))
        [entry] = manifest
        config = json.load(outer.extractfile(entry["Config"]))
        for layer in entry["Layers"]:
            with tarfile.open(fileobj=outer.extractfile(layer), mode="r:") as tar:
                tar.extractall(root, filter="tar")
    return config


def inside(root: str, config: dict, scratch: str) -> None:
    """Runs in the namespaces: the network, the mounts, then each case."""
    c = config["config"]
    uid, gid = c["User"].split(":")
    env = dict(e.split("=", 1) for e in c["Env"])
    argv = c["Entrypoint"] + c["Cmd"]
    [state] = c["Volumes"]
    # A temporary file (`salsa recording export --format mp4`'s) is in the volume: the root is
    # read-only.
    if env.get("TMPDIR") != state:
        fail(f"the image's TMPDIR is {env.get('TMPDIR')!r}, not its volume, {state}")
    health = c["Healthcheck"]["Test"]
    assert health[0] == "CMD", health
    port = int(next(iter(c["ExposedPorts"])).split("/")[0])

    def sh(*cmd: str) -> None:
        subprocess.run(cmd, check=True)

    sh("ip", "link", "set", "lo", "up")
    sh("ip", "link", "add", "eth0", "type", "dummy")
    for addr in (ADDR, GATEWAY, OTHER):
        sh("ip", "addr", "add", f"{addr}/24", "dev", "eth0")
    sh("ip", "link", "set", "eth0", "up")
    sh("ip", "route", "add", "default", "via", GATEWAY)
    for d in ("proc", "dev"):
        os.makedirs(f"{root}/{d}", exist_ok=True)
    # The root read-only, as `docker run --read-only` makes it: the volume, mounted over it below,
    # is all Salsa may write.
    sh("mount", "--bind", root, root)
    sh("mount", "-t", "proc", "proc", f"{root}/proc")
    sh("mount", "--rbind", "/dev", f"{root}/dev")
    sh("mount", "-o", "remount,bind,ro", root)
    volume_mode = os.stat(f"{root}{state}").st_mode & 0o7777

    def volume(name: str, mode: int) -> str:
        """A volume at the state directory, as Docker makes a named one: empty, the image
        directory's mode (or MODE)."""
        vol = os.path.join(scratch, name)
        os.makedirs(vol, exist_ok=True)
        os.chmod(vol, mode)
        sh("mount", "--bind", vol, f"{root}{state}")
        return vol

    def enter() -> None:
        """In the child, before it runs the image's program: a user namespace of its own where it
        is the image's user, the image's root and working directory, then what `--security-opt
        no-new-privileges` and `--cap-drop ALL` give: no new privileges, and an empty bounding
        set (which in the container's user namespace no process can fill again)."""
        os.unshare(os.CLONE_NEWUSER)
        for file, line in (
            ("setgroups", "deny"),
            ("uid_map", f"{uid} 0 1"),
            ("gid_map", f"{gid} 0 1"),
        ):
            with open(f"/proc/self/{file}", "w") as f:
                f.write(line)
        os.chroot(root)
        os.chdir(c["WorkingDir"])
        if LIBC.prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0:
            raise OSError(ctypes.get_errno(), "PR_SET_NO_NEW_PRIVS")
        # Every capability the kernel knows: it answers EINVAL past the last one.
        cap = 0
        while LIBC.prctl(PR_CAPBSET_DROP, cap, 0, 0, 0) == 0:
            cap += 1
        if ctypes.get_errno() != errno.EINVAL or cap == 0:
            raise OSError(ctypes.get_errno(), f"PR_CAPBSET_DROP {cap}")

    def run(cmd: list[str], given: dict | None = None, **kw) -> subprocess.Popen:
        """CMD in the container (enter()), as the image's user, with its environment and GIVEN's
        variables over it (`docker run -e`)."""
        return subprocess.Popen(
            cmd, env={**env, **(given or {})}, preexec_fn=enter, **kw
        )

    def start(
        cmd: list[str], given: dict | None = None
    ) -> tuple[subprocess.Popen, list[str]]:
        log: list[str] = []
        proc = run(cmd, given, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        return proc, log

    def read_until(
        proc: subprocess.Popen, log: list[str], pattern: str
    ) -> re.Match | None:
        """Lines of PROC's stderr until one matches, it ends, or the deadline. LOG gets each."""
        end = time.monotonic() + DEADLINE
        fd = proc.stderr.fileno()
        for line in log:
            if m := re.search(pattern, line):
                return m
        while (left := end - time.monotonic()) > 0:
            ready, _, _ = select.select([fd], [], [], left)
            if not ready:
                break
            chunk = os.read(fd, 65536)
            if not chunk:
                return None
            pending = getattr(proc, "pending", b"") + chunk
            *lines, proc.pending = pending.split(b"\n")
            for raw in lines:
                line = raw.decode(errors="replace")
                log.append(line)
                if m := re.search(pattern, line):
                    return m
        return None

    def rest(proc: subprocess.Popen, log: list[str]) -> None:
        """What PROC, ended, wrote last."""
        data = getattr(proc, "pending", b"") + proc.stderr.read()
        log.extend(data.decode(errors="replace").splitlines())

    def get(path: str, source: str | None = None) -> tuple[int, bytes] | None:
        """GET PATH on the container's port from SOURCE: its status and body, or None when the
        connection is closed with no answer."""
        s = socket.create_connection(
            (ADDR, port), timeout=5, source_address=(source, 0) if source else None
        )
        with s:
            s.sendall(
                f"GET {path} HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\n\r\n".encode()
            )
            data = b""
            try:
                while chunk := s.recv(65536):
                    data += chunk
            except ConnectionResetError:
                pass
        if not data:
            return None
        head, _, body = data.partition(b"\r\n\r\n")
        return int(head.split()[1]), body

    def stop(proc: subprocess.Popen, log: list[str], name: str) -> None:
        # From the moment it says it listens, SIGTERM stops it gracefully.
        if not read_until(proc, log, r"salsa_supervisor: listening addr="):
            fail(f"{name}: salsa serve never said it listens:\n" + "\n".join(log[-20:]))
        t = time.monotonic()
        proc.send_signal(signal.SIGTERM)
        try:
            proc.wait(timeout=GRACE)
        except subprocess.TimeoutExpired:
            proc.kill()
            fail(f"{name}: SIGTERM didn't end it within docker stop's {GRACE:.0f} s")
        rest(proc, log)
        if written := [line for line in log if READ_ONLY in line]:
            fail(
                f"{name}: salsa serve wrote outside its volume, on the read-only root:\n"
                + "\n".join(written)
            )
        if proc.returncode != 0:
            fail(
                f"{name}: it exited {proc.returncode} after SIGTERM:\n"
                + "\n".join(log[-20:])
            )
        step(f"{name}: SIGTERM ended it, status 0", t)

    def first_run(url: str) -> str:
        return rf"salsa serve: first run: open {re.escape(url)}/app/setup#code=\S+ to make the first admin"

    unclean = re.compile(r"unclean shutdown|spool: removed|cgroups: removed")

    # A start, on a new volume.
    vol = volume("volume", volume_mode)
    t = time.monotonic()
    proc, log = start(argv)
    if not read_until(proc, log, first_run(f"http://localhost:{port}")):
        proc.kill()
        fail(
            f"no first-run line at http://localhost:{port} on stderr:\n"
            + "\n".join(log[-30:])
        )
    step("first-run line", t)
    t = time.monotonic()
    got = get("/version", "127.0.0.1")
    version = config["config"]["Labels"]["org.opencontainers.image.version"]
    if not got or got[0] != 200 or json.loads(got[1])["version"] != version:
        fail(f"/version answered {got!r}, not {version}")
    step("/version", t, json.loads(got[1])["version"])
    with open(f"{root}/proc/{proc.pid}/uid_map") as f:
        uid_map = f.read().split()
    if uid_map[:1] != [uid]:
        fail(f"salsa serve runs as {uid_map}, not the image's user {uid}")
    with open(f"{root}/proc/{proc.pid}/status") as f:
        status = dict(line.split(":\t", 1) for line in f.read().splitlines())
    if status["NoNewPrivs"] != "1" or int(status["CapBnd"], 16) != 0:
        fail(
            f"salsa serve runs with NoNewPrivs {status['NoNewPrivs']} and the bounding set "
            f"{status['CapBnd']}, not as --security-opt no-new-privileges --cap-drop ALL give"
        )
    t = time.monotonic()
    check = run(health[1:], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    out, _ = check.communicate(timeout=DEADLINE)
    if check.returncode != 0:
        fail(
            f"the health check ({' '.join(health[1:])}) exited {check.returncode}: {out}"
        )
    step("health check", t, out.strip())
    # The host's connections alone: from the gateway served, from another address refused.
    t = time.monotonic()
    via_gateway = get("/healthz", GATEWAY)
    if not via_gateway or via_gateway[0] != 200:
        fail(f"/healthz from the gateway {GATEWAY} answered {via_gateway!r}")
    # Rootless Podman's pasta: the host's connection from the container's own address.
    via_own = get("/healthz", ADDR)
    if not via_own or via_own[0] != 200:
        fail(f"/healthz from the container's own address {ADDR} answered {via_own!r}")
    if (refused := get("/healthz", OTHER)) is not None:
        fail(f"/healthz from {OTHER}, not the host, answered {refused!r}")
    if not read_until(
        proc,
        log,
        rf"plain HTTP connection from beyond the container's host refused.*peer={re.escape(OTHER)}",
    ):
        fail(f"no warning for the refused connection from {OTHER}")
    step("served to loopback, the gateway and its own address, refused to another address", t)
    stop(proc, log, "stop")
    if any(unclean.search(line) for line in log):
        fail("the first start tidied up after a crash:\n" + "\n".join(log))

    # A start on the same volume: clean, and still in first run (no admin was made). Its public
    # URL is another port's, from the environment alone, as `docker run -e` gives it.
    t = time.monotonic()
    other = "http://localhost:9443"
    proc, log = start(argv, {"SALSA_PUBLIC_URL": other})
    if not read_until(proc, log, first_run(other)):
        proc.kill()
        fail(
            f"no first-run line at {other} at the second start:\n"
            + "\n".join(log[-30:])
        )
    if not any(
        f"settings from the environment: SALSA_PUBLIC_URL={other} (--public-url)"
        in line
        for line in log
    ):
        fail(
            "the log doesn't say the public URL came from the environment:\n"
            + "\n".join(log)
        )
    step(
        f"second start on the same volume, -e SALSA_PUBLIC_URL={other}: first-run line",
        t,
    )
    stop(proc, log, "second stop")
    if found := [line for line in log if unclean.search(line)]:
        fail("the start after a stop tidied up after a crash:\n" + "\n".join(found))
    if not os.path.exists(os.path.join(vol, "salsa.db")):
        fail("the volume holds no salsa.db")
    sh("umount", f"{root}{state}")

    # Refused at the start, with the reason: a volume the image's user can't write.
    volume("locked", 0o555)
    t = time.monotonic()
    proc, log = start(argv)
    if not read_until(
        proc,
        log,
        r"salsa serve: the state directory \S+ isn't writable: .*-v salsa:/var/lib/salsa",
    ):
        proc.kill()
        fail(
            "a volume its user can't write wasn't refused with the reason:\n"
            + "\n".join(log[-20:])
        )
    if proc.wait(timeout=DEADLINE) == 0:
        fail("salsa serve exited 0 on a volume it can't write")
    step("a volume the image's user can't write: refused at the start", t)
    sh("umount", f"{root}{state}")

    # And an https public URL with no [tls].
    volume("volume-https", volume_mode)
    t = time.monotonic()
    proc, log = start(argv, {"SALSA_PUBLIC_URL": "https://salsa.example:8443"})
    if not read_until(
        proc,
        log,
        r"salsa serve: SALSA_PUBLIC_URL \"https://salsa.example:8443\" is https, which in a container needs \[tls\]",
    ):
        proc.kill()
        fail(
            "an https public URL without [tls] wasn't refused with the reason:\n"
            + "\n".join(log[-20:])
        )
    if proc.wait(timeout=DEADLINE) != 2:
        fail(
            f"salsa serve exited {proc.returncode} on an https public URL without [tls], not 2"
        )
    step("an https public URL with no [tls]: refused at the start", t)


def main() -> None:
    if len(sys.argv) == 5 and sys.argv[1] == "--inside":
        _, _, root, config, scratch = sys.argv
        with open(config) as f:
            inside(root, json.load(f), scratch)
        return
    if len(sys.argv) != 2:
        print(__doc__.split("\n\n")[1], file=sys.stderr)
        sys.exit(2)
    image = sys.argv[1]
    base = os.environ.get("GATE_TMP") or os.path.expanduser("~/scratch")
    os.makedirs(base, exist_ok=True)
    scratch = tempfile.mkdtemp(prefix="container-start-", dir=base)
    try:
        root = os.path.join(scratch, "root")
        t = time.monotonic()
        config = unpack(image, root)
        step(
            "unpacked",
            t,
            f"{image}: {config['architecture']}, user {config['config']['User']}",
        )
        # The image carries Salsa's licence and its notice of the works of others.
        t = time.monotonic()
        repo = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
        for name in ("LICENSE", "NOTICE", "THIRD-PARTY-NOTICES"):
            inside_image = os.path.join(root, "usr/share/doc/salsa", name)
            if not os.path.isfile(inside_image):
                fail(f"the image has no /usr/share/doc/salsa/{name}")
            with open(inside_image, "rb") as got:
                with open(os.path.join(repo, name), "rb") as want:
                    if got.read() != want.read():
                        fail(f"the image's /usr/share/doc/salsa/{name} isn't the repository's")
        step("LICENSE, NOTICE and THIRD-PARTY-NOTICES", t, "/usr/share/doc/salsa")
        # And the licence texts of its libraries: every store path it holds is named by
        # licences/README, with a source, and each text beside it is the repository's, whole.
        t = time.monotonic()
        texts = os.path.join(root, "usr/share/doc/salsa/licences")
        try:
            with open(os.path.join(texts, "README")) as f:
                readme = f.read()
        except OSError:
            fail("the image has no /usr/share/doc/salsa/licences/README")
        stores = sorted(os.listdir(os.path.join(root, "nix/store")))
        if not stores:
            fail("the image holds no Nix store path")
        for store in stores:
            if f"Built as: /nix/store/{store}\n" not in readme:
                fail(f"the image holds /nix/store/{store}, which its licences/README doesn't name")
        if "nss-cacert-" not in readme:
            fail("the image's licences/README doesn't name the CA certificates")
        if readme.count("\n  Source: https://") < 6 or "github.com/NixOS/nixpkgs/tree/" not in readme:
            fail("the image's licences/README doesn't say where each library's source is")
        shipped = sorted(
            os.path.relpath(os.path.join(folder, name), texts)
            for folder, _, names in os.walk(texts)
            for name in names
            if (folder, name) != (texts, "README")
        )
        for name in shipped:
            with open(os.path.join(texts, name), "rb") as got:
                try:
                    with open(os.path.join(repo, "licences", name), "rb") as want:
                        if got.read() != want.read():
                            fail(f"the image's licences/{name} isn't the repository's")
                except OSError:
                    fail(f"the image's licences/{name} isn't one of the repository's texts")
        # The licences the image's libraries are under, each in full: GPL 3 and the GCC Runtime
        # Library Exception, LGPL 2.1 (glibc), LGPL 3 and GPL 2 (libidn2), MPL 2.0, zlib's.
        marks = {
            "GNU GENERAL PUBLIC LICENSE Version 3, 29 June 2007": "END OF TERMS AND CONDITIONS",
            "GCC RUNTIME LIBRARY EXCEPTION Version 3.1, 31 March 2009": "Target Code",
            "GNU LESSER GENERAL PUBLIC LICENSE Version 2.1, February 1999": "END OF TERMS AND CONDITIONS",
            "GNU LESSER GENERAL PUBLIC LICENSE Version 3, 29 June 2007": "Combined Works",
            "GNU GENERAL PUBLIC LICENSE Version 2, June 1991": "END OF TERMS AND CONDITIONS",
            "Mozilla Public License Version 2.0": "Exhibit B",
            "This software is provided 'as-is'": "Jean-loup Gailly",
        }
        whole = []
        for name in shipped:
            with open(os.path.join(texts, name), errors="replace") as f:
                whole.append(" ".join(f.read().split()))
        for head, tail in marks.items():
            if not any(head in text and tail in text for text in whole):
                fail(f"no text of the image's licences/ is the whole of: {head}")
        step("licences", t, f"{len(stores)} store paths named, {len(shipped)} texts")
        with open(os.path.join(scratch, "config.json"), "w") as f:
            json.dump(config, f)
        # Root of a user namespace of its own, with mount, network and pid namespaces: what a
        # runtime gives a container. --kill-child: nothing outlives the check.
        status = subprocess.run(
            [
                UNSHARE,
                "--user",
                "--map-root-user",
                "--mount",
                "--net",
                "--pid",
                "--fork",
                "--kill-child",
                "--",
                sys.executable,
                "-I",
                os.path.abspath(__file__),
                "--inside",
                root,
                os.path.join(scratch, "config.json"),
                scratch,
            ],
            check=False,
        ).returncode
        sys.exit(status)
    finally:
        # The image's store paths are read-only directories.
        for dirpath, dirnames, _ in os.walk(scratch):
            for d in dirnames:
                p = os.path.join(dirpath, d)
                if not os.path.islink(p):
                    os.chmod(p, 0o755)
        shutil.rmtree(scratch, ignore_errors=True)


if __name__ == "__main__":
    main()
