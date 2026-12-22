#!/usr/bin/env python3
"""Clients by the thousand: what an idle Salsa client's link costs one node, and a restart's storm.

One `salsa serve` (`--dev`, or with `--login` signed in through the test IdP), started with the
soft limit of 1,024 open files that systemd gives a service (the edge raises its own), an enrolment key
for a folder, and `salsa-dev fleet --clients N` (default 5,000) enrolled and linked to it:

1. **Before the links:** the edge's memory (its RSS, after a settle) and, over a window, its CPU
   and its store calls (`GET /api/dev/clients`, `--dev` only): what the node costs with no link.
2. **With N links idle:** the same, again, once all are linked (their first links dialed
   [`LINK_AT_ONCE`] at a time). A link's memory is the RSS it added over N; its CPU and the store
   calls it adds are the window's over the first window's.
3. **The storm:** every process of the node killed (SIGKILL, as its machine dies) and started again
   on its state directory and port. The time until every client is linked again, the most tries in
   a row of any client, the fleet's errors, and meanwhile a person's request every half a second,
   timed: with `--login` a whole sign-in (the server's /auth/oidc/start, the IdP's form, the
   callback), else the admin API's first page of targets as `--dev`'s user.

Prints one JSON object (the measure line's metrics read it); its progress goes to stderr. Every
wait has a deadline. `--keep DIR` leaves the server's and the fleet's logs there.
"""

from __future__ import annotations

import argparse
import importlib.machinery
import importlib.util
import json
import os
import resource
import shutil
import signal
import socket
import ssl
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
from pathlib import Path

ROOT = Path(os.environ.get("REPO_ROOT") or Path(__file__).resolve().parents[2])
# tools/held_port.py: salsa serve's port, held from the pick until the server takes it.
sys.path.insert(0, str(ROOT / "tools"))
import held_port

SALSA = os.environ.get("SALSA_BIN") or str(ROOT / "target/release/salsa")
SALSA_DEV = os.environ.get("SALSA_DEV_BIN") or str(ROOT / "target/release/salsa-dev")
TLS = ssl._create_unverified_context()
TICK = os.sysconf("SC_CLK_TCK")
# The fleet's first links, at most this many dialed at once: twice the edge's own turns
# (salsa_client.rs's LINK_AT_ONCE), so that its turns are always taken and none waits long. All at
# once, a slow minute (a load of 10, a store that stalls) left thousands of dials waiting their
# turn, refused and dialed again, and the memory they held was still the edge's once they were
# gone: an idle link read 47 to 60 kB on the same build. The storm dials all at once, as clients
# do.
LINK_AT_ONCE = 8


class Fail(Exception):
    pass


def say(*what) -> None:
    print("clients:", *what, file=sys.stderr, flush=True)


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def wait_for(seconds: float, what: str, test, every: float = 0.2):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        got = test()
        if got:
            return got
        time.sleep(every)
    raise Fail(f"{what}: not within {seconds:g} s")


def run(*args: str, timeout: float = 60) -> str:
    p = subprocess.run(list(args), capture_output=True, text=True, timeout=timeout)
    if p.returncode != 0:
        raise Fail(f"{' '.join(args[:4])}… exited {p.returncode}: {(p.stderr or p.stdout)[-800:]}")
    return p.stdout


def agent_run():
    """tools/harness/agent-run, whose sign-in this uses (as a person signs in)."""
    loader = importlib.machinery.SourceFileLoader("salsa_agent_run", str(ROOT / "tools/harness/agent-run"))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


class Server:
    """One `salsa serve`, on a port that stays its own across a restart."""

    def __init__(self, w: Path, login: bool):
        self.w, self.login = w, login
        self.state = w / "state"
        self.state.mkdir(mode=0o700)
        # The IdP's redirect URI names the port: held until salsa serve's first start takes it.
        self.held = held_port.hold()
        self.port = self.held.port
        self.url = f"https://{'localhost' if login else '127.0.0.1'}:{self.port}"
        self.log = w / "serve.log"
        self.config = w / "salsa.toml"
        self.config.write_text("[dialer]\nallow_loopback = true\n")
        self.idp: subprocess.Popen | None = None
        self.proc: subprocess.Popen | None = None

    def start_idp(self) -> None:
        out = self.w / "idp.json"
        with open(out, "wb") as f, open(self.w / "idp.log", "wb") as log:
            self.idp = subprocess.Popen(
                [SALSA_DEV, "testenv", "idp", "--json", "--port", str(free_port()),
                 "--redirect-uri", f"{self.url}/auth/oidc/callback"],
                stdout=f, stderr=log, stdin=subprocess.DEVNULL, start_new_session=True)

        def ready():
            try:
                return json.loads(out.read_text())
            except (OSError, ValueError):
                if self.idp.poll() is not None:
                    raise Fail(f"the test IdP exited {self.idp.returncode}")
                return None
        idp = wait_for(30, "the test IdP", ready, 0.05)
        self.config.write_text(
            "[admin]\nroles = [\"admin\"]\nstep_up = false\n\n[oidc]\n"
            f"issuer = {json.dumps(idp['issuer'])}\nclient_id = {json.dumps(idp['client_id'])}\n"
            f"client_secret_file = {json.dumps(idp['client_secret_file'])}\nca_file = {json.dumps(idp['ca_file'])}\n\n"
            "[dialer]\nallow_loopback = true\n")
        run(SALSA, "user", "grant", "frank@example.test", "admin", "--state-dir", str(self.state))

    def start(self) -> None:
        self.since = self.log.stat().st_size if self.log.exists() else 0
        args = [SALSA, "serve", "--listen", f"127.0.0.1:{self.port}", "--state-dir", str(self.state),
                "--config", str(self.config), "--webtransport", "off", "--web-root", str(ROOT / "web/dist")]
        args += ["--public-url", self.url] if self.login else ["--dev"]
        with open(self.log, "ab") as log:
            self.proc = self.held.popen(args, stdout=log, stderr=log, stdin=subprocess.DEVNULL,
                                        start_new_session=True, preexec_fn=systemd_files)

        def up():
            if self.proc.poll() is not None:
                raise Fail(f"salsa serve ended (exit {self.proc.returncode}): {self.tail()}")
            with open(self.log, "rb") as log:
                log.seek(self.since)
                return b'"event":"listening"' in log.read()
        wait_for(60, "salsa serve listening", up, 0.05)

    def tail(self) -> str:
        return self.log.read_text(errors="replace")[-1500:] if self.log.exists() else ""

    def edge(self) -> int:
        """The edge's pid: the process of this server's session whose command is `salsa edge`."""
        for pid in self.session():
            try:
                argv = Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")
            except OSError:
                continue
            if len(argv) > 1 and argv[1] == b"edge":
                return pid
        raise Fail("no `salsa edge` process in the server's session")

    def session(self) -> list[int]:
        out = []
        for entry in os.listdir("/proc"):
            if not entry.isdigit():
                continue
            try:
                stat = Path(f"/proc/{entry}/stat").read_text()
            except OSError:
                continue
            if int(stat[stat.rindex(")") + 2:].split()[3]) == self.proc.pid:
                out.append(int(entry))
        return out

    def kill(self) -> None:
        """Every process of the server at once, as its machine dies."""
        if self.proc is None:
            return
        for pid in self.session():
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        self.proc.wait(timeout=20)
        wait_for(20, "the server's processes gone", lambda: not self.session())

    def stop(self) -> None:
        self.kill()
        if self.idp and self.idp.poll() is None:
            os.killpg(self.idp.pid, signal.SIGTERM)
            self.idp.wait(timeout=10)

    def dev(self) -> dict:
        with urllib.request.urlopen(f"{self.url}/api/dev/clients", timeout=10, context=TLS) as r:
            return json.loads(r.read())


def systemd_files() -> None:
    """The open files' soft limit a service gets from systemd, 1,024: the edge raises its own."""
    _, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
    resource.setrlimit(resource.RLIMIT_NOFILE, (min(1024, hard), hard))


def rss_kb(pid: int) -> int:
    for line in Path(f"/proc/{pid}/status").read_text().splitlines():
        if line.startswith("VmRSS:"):
            return int(line.split()[1])
    raise Fail(f"no VmRSS for {pid}")


def cpu_ticks(pid: int) -> int:
    stat = Path(f"/proc/{pid}/stat").read_text()
    fields = stat[stat.rindex(")") + 2:].split()
    return int(fields[11]) + int(fields[12])


def load() -> float:
    return os.getloadavg()[0]


class Fleet:
    """`salsa-dev fleet`, its report lines read as they come."""

    def __init__(self, w: Path, url: str, key: str, n: int):
        self.out = w / "fleet.out"
        with open(self.out, "wb") as out, open(w / "fleet.err", "wb") as err:
            self.proc = subprocess.Popen(
                [SALSA_DEV, "fleet", "--url", url, "--key", key, "--clients", str(n), "--every", "0.5",
                 "--state", str(w / "fleet.json"), "--enrol-at-once", "16",
                 "--link-at-once", str(LINK_AT_ONCE)],
                stdout=out, stderr=err, stdin=subprocess.DEVNULL, start_new_session=True)

    def last(self) -> dict:
        if self.proc.poll() is not None:
            raise Fail(f"salsa-dev fleet exited {self.proc.returncode}: {(self.out.parent / 'fleet.err').read_text()[-600:]}")
        lines = self.out.read_text(errors="replace").splitlines()
        for line in reversed(lines):
            try:
                return json.loads(line)
            except ValueError:
                continue
        return {}

    def stop(self) -> dict:
        if self.proc.poll() is None:
            os.killpg(self.proc.pid, signal.SIGTERM)
            self.proc.wait(timeout=30)
        lines = [json.loads(l) for l in self.out.read_text().splitlines() if l.startswith("{")]
        return lines[-1] if lines else {}


def idle(server: Server, pid: int, seconds: float) -> dict:
    """The edge's CPU (in % of one CPU) and, on --dev, its store calls a minute, over SECONDS."""
    calls = server.dev()["store_calls"] if not server.login else None
    ticks, t = cpu_ticks(pid), time.monotonic()
    time.sleep(seconds)
    ticks, t = cpu_ticks(pid) - ticks, time.monotonic() - t
    out = {"cpu_pct": round(100 * ticks / TICK / t, 2), "seconds": round(t, 1), "load": round(load(), 1)}
    if calls is not None:
        out["store_calls_per_min"] = round((server.dev()["store_calls"] - calls) * 60 / t, 1)
    return out


def person(server: Server, A) -> float:
    """A person's request, timed (s): a whole sign-in with --login, else the admin's first page."""
    t = time.monotonic()
    if server.login:
        A.SESSIONS.clear()
        A.sign_in(server.url, "frank@example.test")
    else:
        request = urllib.request.Request(f"{server.url}/api/v1/admin/targets?limit=50",
                                         headers={"Sec-Fetch-Site": "same-origin", "Origin": server.url})
        with urllib.request.urlopen(request, timeout=30, context=TLS) as r:
            r.read()
    return time.monotonic() - t


def main() -> int:
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--clients", type=int, default=5000)
    p.add_argument("--window", type=float, default=30, help="the idle windows, in seconds")
    p.add_argument("--login", action="store_true", help="sign in through the test IdP (no store calls read)")
    p.add_argument("--no-storm", action="store_true")
    p.add_argument("--keep", type=Path, help="keep the logs in DIR")
    a = p.parse_args()
    base = os.environ.get("GATE_TMP")
    w = Path(tempfile.mkdtemp(prefix="clients-", dir=base))
    server = Server(w, a.login)
    fleet = None
    out: dict = {"clients": a.clients, "mode": "login" if a.login else "dev"}
    A = None
    ok = False
    try:
        if a.login:
            A = agent_run()
            server.start_idp()
        server.start()
        pid = server.edge()
        time.sleep(5)
        out["before"] = {"rss_kb": rss_kb(pid), **idle(server, pid, a.window)}
        say("before:", json.dumps(out["before"]))
        if a.login:
            out["sign_in_quiet_s"] = round(person(server, A), 3)
        key = run(SALSA, "target", "key", "add", "fleet", "--offers", "desktop", "--cap", str(a.clients),
                  "--per-minute", "10000", "--state-dir", str(server.state)).splitlines()[0].strip()
        t = time.monotonic()
        fleet = Fleet(w, server.url, key, a.clients)

        def all_linked():
            r = fleet.last()
            if r.get("errors", {}).get("enrol"):
                raise Fail(f"enrolments failed: {r['errors']['enrol']}")
            return r if r.get("linked") == a.clients else None
        wait_for(600, f"{a.clients} clients linked", all_linked, 0.5)
        out["link_all_s"] = round(time.monotonic() - t, 1)
        say(f"{a.clients} linked in {out['link_all_s']} s")
        time.sleep(10)
        links = server.dev()["links"] if not a.login else a.clients
        if links != a.clients:
            raise Fail(f"the node holds {links} links, not {a.clients}")
        out["linked"] = {"rss_kb": rss_kb(pid), **idle(server, pid, a.window)}
        say("linked:", json.dumps(out["linked"]))
        out["link_kb"] = round((out["linked"]["rss_kb"] - out["before"]["rss_kb"]) / a.clients, 1)
        out["idle_cpu_pct"] = out["linked"]["cpu_pct"]
        out["idle_cpu_pct_per_1000"] = round((out["linked"]["cpu_pct"] - out["before"]["cpu_pct"]) * 1000 / a.clients, 3)
        if not a.login:
            added = out["linked"]["store_calls_per_min"] - out["before"]["store_calls_per_min"]
            out["store_calls_per_min_per_1000"] = round(added * 1000 / a.clients, 2)
        if not a.no_storm:
            out["storm"] = storm(server, fleet, a.clients, A)
        out["fleet"] = fleet.stop()
        fleet = None
        print(json.dumps(out))
        ok = True
        return 0
    except Fail as e:
        print(f"FAIL: {e}", file=sys.stderr)
        if fleet:
            print(json.dumps(fleet.last())[:1500], file=sys.stderr)
        return 1
    finally:
        if fleet:
            fleet.stop()
        server.stop()
        if a.keep:
            a.keep.mkdir(parents=True, exist_ok=True)
            for f in ("serve.log", "fleet.out", "fleet.err", "idp.log"):
                if (w / f).exists():
                    shutil.copy(w / f, a.keep / f)
        if ok:
            shutil.rmtree(w, ignore_errors=True)
        else:  # kept for the failed line's copy of its scratch (the server's and the fleet's logs)
            print(f"the server's and the fleet's logs: {w}", file=sys.stderr)


def storm(server: Server, fleet: Fleet, n: int, A) -> dict:
    """The node killed and started again: until every client is linked, a person's request every
    half a second, timed."""
    before = fleet.last()
    server.kill()
    killed = time.monotonic()
    wait_for(30, "the fleet seeing its links drop", lambda: fleet.last().get("linked", n) < n // 2, 0.1)
    server.start()
    started = time.monotonic()
    times: list[float] = []
    errors: list[str] = []
    done = threading.Event()

    def people():
        while not done.is_set():
            t = time.monotonic()
            try:
                times.append(person(server, A))
            except Exception as e:  # a refusal or a timeout is a failure of the line, said below
                errors.append(f"{type(e).__name__}: {e}"[:300])
            done.wait(max(0.0, 0.5 - (time.monotonic() - t)))
    th = threading.Thread(target=people, daemon=True)
    th.start()
    try:
        r = wait_for(180, f"all {n} clients linked again", lambda: (x := fleet.last()).get("linked") == n and x, 0.25)
    finally:
        done.set()
        th.join(timeout=60)
    relinked = time.monotonic()
    after = fleet.last()
    out = {
        "down_s": round(started - killed, 1),
        "relink_s": round(relinked - started, 1),
        "relink_from_kill_s": round(relinked - killed, 1),
        "worst_tries": after.get("worst_tries"),
        "tries_failed": after.get("tries_failed", 0) - before.get("tries_failed", 0),
        "errors": after.get("errors"),
        "person_n": len(times),
        "person_max_s": round(max(times), 3) if times else None,
        "person_p50_s": round(statistics.median(times), 3) if times else None,
        "person_errors": errors[:5],
        "person_failed": len(errors),
        "load": round(load(), 1),
    }
    say("storm:", json.dumps(out))
    return out


if __name__ == "__main__":
    sys.exit(main())
