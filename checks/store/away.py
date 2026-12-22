#!/usr/bin/env python3
"""The store away, black-box: a `salsa serve --dev` on Postgres (`[store] url`, a throwaway
tools/pg-scratch server) rides out its database stopping for 30 s, and carries on when it is back.

1. Two terminal sessions on an SSH target (`salsa-dev probe term --script`), A and B, each echoing.
2. Postgres stopped (`pg_ctl stop -m fast`, as `systemctl stop postgresql` does) for 30 s. Meanwhile:
   - A keeps echoing: what it types comes back, again and again, the whole time;
   - B is closed, and its probe ends cleanly: its `session.closed` waits in the audit queue;
   - a launch (`launch_create`) is refused 503 `store_away`, retryable, not `internal`;
   - the dev agent's calls with the access token it got before, a
     `salsa-dev mcp call` and a REST `GET /api/v1/sessions`, are refused 503 `store_away`,
     retryable, never 401; and an agent with no token yet is told 503 `temporarily_unavailable`
     at the token endpoint.
3. Postgres started again on the same data, the server not restarted:
   - a launch works at once, and a new terminal session opens and answers;
   - the agent's next calls work with the token it had: no new one;
   - A echoes still, and ends;
   - `salsa audit verify` passes, and the log has what was made while the store was away
     (B's `session.closed`), and A's.

Every wait has a deadline. It prints `ok: …` lines, or `FAIL: …` and exits 1.
"""

from __future__ import annotations

import json
import os
import shutil
import signal
import ssl
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(os.environ.get("REPO_ROOT") or Path(__file__).resolve().parents[2])
SALSA = os.environ.get("SALSA_BIN") or str(ROOT / "target/release/salsa")
# tools/held_port.py: salsa serve's port, held from the pick until the server takes it.
sys.path.insert(0, str(ROOT / "tools"))
import held_port

SALSA_DEV = os.environ.get("SALSA_DEV_BIN") or str(ROOT / "target/release/salsa-dev")
PG_SCRATCH = str(ROOT / "tools/pg-scratch")
# How long Postgres is away.
AWAY_S = 30
# How many of A's echoes must come back while it is away, at the least (it makes about ten).
AWAY_ECHOES = 5


class Fail(Exception):
    pass


def wait_for(seconds: float, what: str, test) -> None:
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if test():
            return
        time.sleep(0.05)
    raise Fail(f"{what}: not within {seconds:g} s")


def run(*args: str, check: bool = True, timeout: float = 60) -> subprocess.CompletedProcess:
    p = subprocess.run(list(args), capture_output=True, text=True, timeout=timeout)
    if check and p.returncode != 0:
        raise Fail(f"{' '.join(args[:4])}… exited {p.returncode}: {(p.stderr or p.stdout)[-800:]}")
    return p


def script(path: Path, steps: list[dict]) -> Path:
    path.write_text("".join(json.dumps(s) + "\n" for s in steps))
    return path


def echo(word: str, n: int) -> list[dict]:
    """Types `echo WORD-$((n+1))` and waits for WORD-(n+1): the shell's answer, not the echo of
    what was typed."""
    return [{"type": f"echo {word}-$(({n}+1))\r"}, {"wait": f"{word}-{n + 1}", "timeout_ms": 10000}]


def main() -> int:
    w = Path(tempfile.mkdtemp(prefix="store-away-", dir=os.environ.get("GATE_TMP")))
    pg = w / "pg"
    procs: list[subprocess.Popen] = []
    server: subprocess.Popen | None = None
    log = w / "serve.log"
    status = 1
    try:
        url = run(PG_SCRATCH, "start", str(pg), timeout=120).stdout.strip()
        data = pg / "data"
        state = w / "node"
        state.mkdir(mode=0o700)
        (w / "user-ca.pub").write_text(run(SALSA, "ca", "show", "--state-dir", str(state)).stdout)
        sshd = subprocess.Popen([SALSA_DEV, "testenv", "sshd", "--json", "--user-ca", str(w / "user-ca.pub"),
                                 "--target", "dev-ssh"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                stdin=subprocess.DEVNULL, text=True, start_new_session=True)
        procs.append(sshd)
        info = json.loads(sshd.stdout.readline())
        config = w / "serve.toml"
        config.write_text("[[target]]\nname = \"dev-ssh\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\n"
                          f"port = {info['port']}\nuser = {json.dumps(info['user'])}\n"
                          f"host_key_sha256 = {json.dumps(info['host_key_sha256'])}\n\n"
                          f"[store]\nurl = {json.dumps(url)}\n")
        held = held_port.hold()
        port = held.port
        with open(log, "ab") as out:
            server = held.popen(
                [SALSA, "serve", "--dev", "--listen", f"127.0.0.1:{port}", "--state-dir", str(state),
                 "--config", str(config), "--webtransport", "off"],
                stdout=out, stderr=out, stdin=subprocess.DEVNULL, start_new_session=True)

        def listening() -> bool:
            if server.poll() is not None:
                raise Fail(f"salsa serve ended (exit {server.returncode}): {log.read_text()[-1500:]}")
            return b'"event":"listening"' in log.read_bytes()
        wait_for(60, "salsa serve listening", listening)
        swp = f"wss://127.0.0.1:{port}/swp"
        by_config = ["--config", str(config), "--state-dir", str(state)]

        # The dev agent, with an access token got now, before the store goes.
        agent_file = str(state / "dev-agent.json")
        got = json.loads(run(SALSA_DEV, "agent", "token", "--agent-file", agent_file, "--insecure").stdout)
        if got["status"] != 200:
            raise Fail(f"the dev agent's token: {got['status']} {got['body']}")
        token = got["body"]["access_token"]
        sessions_url = f"https://127.0.0.1:{port}/api/v1/sessions"
        insecure = ssl.create_default_context()
        insecure.check_hostname = False
        insecure.verify_mode = ssl.CERT_NONE

        def rest() -> tuple[int, dict]:
            """The agent's GET /api/v1/sessions with its token and a fresh proof."""
            lines = run(SALSA_DEV, "agent", "headers", "--agent-file", agent_file, "--insecure",
                        "--method", "GET", "--url", sessions_url, "--token", token).stdout.splitlines()
            headers = dict(line.split(": ", 1) for line in lines if ": " in line)
            try:
                with urllib.request.urlopen(urllib.request.Request(sessions_url, headers=headers),
                                            context=insecure, timeout=30) as r:
                    return r.status, json.loads(r.read() or b"{}")
            except urllib.error.HTTPError as e:
                return e.code, json.loads(e.read() or b"{}")

        def mcp_call(*extra: str) -> subprocess.CompletedProcess:
            """The agent's `salsa-dev mcp call` of session_open on dev-ssh."""
            return run(SALSA_DEV, "mcp", "call", "--dev", "--state-dir", str(state), "--insecure", *extra,
                       "session_open", '{"target": "dev-ssh"}', check=False)

        def launch() -> tuple[int, dict]:
            p = run(SALSA_DEV, "ticket", "launch", "--url", swp, "--insecure", "--target", "dev-ssh", timeout=30)
            got = json.loads(p.stdout)
            return got["status"], got["body"]

        def probe(name: str, steps: list[dict]) -> subprocess.Popen:
            out = w / name
            p = subprocess.Popen(
                [SALSA_DEV, "probe", "term", "--url", swp, "--insecure", "--target", "dev-ssh",
                 "--script", str(script(w / f"{name}.jsonl", steps)), "--out", str(out)],
                stdout=open(w / f"{name}.log", "wb"), stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
                start_new_session=True)
            procs.append(p)
            return p

        # 1. A and B, each echoing; each says it is ready by a file (`scrollback` writes it now).
        rounds = 14  # about 30 s of echoes, one every 2 s
        a_steps = echo("BEFORE", 41) + [{"scrollback": "ready"}, {"sleep_ms": 1000}]
        for i in range(rounds):
            a_steps += echo("AWAY", 100 + i) + [{"scrollback": f"away{i}"}, {"sleep_ms": 2000}]
        # Then, past the outage's end (its 30 s and a start), one more echo before A ends.
        a_steps += [{"sleep_ms": 9000}] + echo("AFTER", 6) + [{"scrollback": "after"}]
        a = probe("a", a_steps)
        b = probe("b", echo("BEE", 1) + [{"scrollback": "ready"}, {"sleep_ms": 6000}])
        wait_for(30, "A and B open and echoing",
                 lambda: (w / "a/ready.json").exists() and (w / "b/ready.json").exists())
        sessions = {n: json.loads((w / n / "session.json").read_text())["session_id"] for n in ("a", "b")}
        print(f"ok: two terminal sessions on Postgres, A ({sessions['a']}) and B ({sessions['b']}), echoing")

        # 2. Postgres away.
        stopped_at = time.monotonic()
        run("pg_ctl", "-D", str(data), "-m", "fast", "-w", "stop", timeout=60)
        echoed: list[float] = []
        refused: dict | None = None
        agent_refused = False
        b_ended_at: float | None = None
        while time.monotonic() - stopped_at < AWAY_S:
            for i in range(rounds):
                if (w / f"a/away{i}.json").exists() and i >= len(echoed):
                    echoed.append(time.monotonic() - stopped_at)
            if b_ended_at is None and b.poll() is not None:
                b_ended_at = time.monotonic() - stopped_at
                if b.returncode != 0:
                    raise Fail(f"B's probe failed while the store was away (exit {b.returncode}): "
                               f"{(w / 'b.log').read_text()[-800:]}")
            if refused is None and time.monotonic() - stopped_at > 3:
                code, body = launch()
                if code != 503 or body.get("code") != "store_away" or body.get("retryable") is not True:
                    raise Fail(f"a launch while the store is away answered {code} {body}: want 503 store_away, retryable")
                refused = body
            if not agent_refused and time.monotonic() - stopped_at > 3:
                code, body = rest()
                error = body.get("error") or {}
                if (code, error.get("code"), error.get("retryable")) != (503, "store_away", True):
                    raise Fail(f"the agent's REST call while the store is away answered {code} {body}: "
                               "want 503 store_away, retryable")
                p = mcp_call("--access-token", token)
                said = p.stdout + p.stderr
                if (p.returncode == 0 or "answered HTTP 503" not in said
                        or '"data":{"code":"store_away","retryable":true}' not in said):
                    raise Fail(f"the agent's salsa-dev mcp call while the store is away (exit {p.returncode}): "
                               f"{said[-800:]}: want HTTP 503, store_away, retryable")
                p = mcp_call()
                said = p.stdout + p.stderr
                if (p.returncode == 0 or "the token request answered HTTP 503" not in said
                        or "temporarily_unavailable" not in said):
                    raise Fail(f"a new agent's salsa-dev mcp call while the store is away (exit {p.returncode}): "
                               f"{said[-800:]}: want its token request answered 503 temporarily_unavailable")
                agent_refused = True
            if a.poll() is not None:
                raise Fail(f"A's probe ended while the store was away (exit {a.returncode}): "
                           f"{(w / 'a.log').read_text()[-800:]}")
            time.sleep(0.1)
        if server.poll() is not None:
            raise Fail(f"salsa serve ended while the store was away: {log.read_text()[-1500:]}")
        if len(echoed) < AWAY_ECHOES:
            raise Fail(f"A echoed {len(echoed)} times in the {AWAY_S} s the store was away, at "
                       f"{[round(t, 1) for t in echoed]} s: want {AWAY_ECHOES} at least")
        if b_ended_at is None:
            raise Fail("B's probe didn't end while the store was away")
        if refused is None:
            raise Fail("no launch was tried while the store was away")
        if not agent_refused:
            raise Fail("no agent's call was tried while the store was away")
        print(f"ok: Postgres stopped for {AWAY_S} s: A echoed {len(echoed)} times meanwhile (the last at "
              f"{echoed[-1]:.1f} s), B closed cleanly at {b_ended_at:.1f} s, a launch was refused 503 "
              f"store_away ({refused.get('detail')}), and the agent's REST and MCP calls 503 store_away, "
              "retryable, a new agent's token request 503 temporarily_unavailable")

        # 3. Back: no restart of the server.
        run(PG_SCRATCH, "start", str(pg), timeout=120)
        code, body = launch()
        if code not in (200, 201) or "code" not in body or body.get("status"):
            raise Fail(f"the first launch with Postgres back answered {code} {body}: want a launch code")
        p = run(SALSA_DEV, "probe", "term", "--url", swp, "--insecure", "--target", "dev-ssh", "--script",
                str(script(w / "c.jsonl", echo("NEW", 9))), "--out", str(w / "c"), timeout=60, check=False)
        if p.returncode != 0:
            raise Fail(f"a new terminal session with Postgres back failed: {(p.stdout + p.stderr)[-800:]}")
        print("ok: with Postgres back, the first launch worked and a new terminal session answered, no restart")
        code, body = rest()
        if code != 200:
            raise Fail(f"the agent's REST call with Postgres back answered {code} {body}: want 200")
        p = mcp_call("--access-token", token)
        if p.returncode != 0:
            raise Fail(f"the agent's salsa-dev mcp call with Postgres back (exit {p.returncode}): "
                       f"{(p.stdout + p.stderr)[-800:]}")
        print("ok: with Postgres back, the agent's REST and MCP calls worked with the token it had")
        try:
            a.wait(timeout=60)
        except subprocess.TimeoutExpired:
            raise Fail("A's probe didn't end within 60 s of Postgres's return")
        if a.returncode != 0 or not (w / "a/after.json").exists():
            raise Fail(f"A after the store came back (exit {a.returncode}): {(w / 'a.log').read_text()[-800:]}")

        def closed() -> set[str]:
            entries = json.loads(run(SALSA, "audit", "list", "--limit", "0", "--json", *by_config).stdout)["entries"]
            return {e["subject"] for e in entries if e["action"] == "session.closed"}
        try:
            wait_for(10, "A's and B's session.closed in the audit log", lambda: set(sessions.values()) <= closed())
        except Fail as e:
            raise Fail(f"{e}: closed are {sorted(closed())}, want A's and B's {sorted(sessions.values())}")
        verified = json.loads(run(SALSA, "audit", "verify", "--json", *by_config).stdout)
        if not verified.get("ok"):
            raise Fail(f"salsa audit verify after the store came back: {verified}")
        print(f"ok: the audit log has B's session.closed made while the store was away, and A's, and "
              f"verifies ({verified.get('last_seq')} entries)")
        status = 0
    except Fail as e:
        print(f"FAIL: {e}")
        if log.exists():
            print(f"--- salsa serve's log, the end:\n{log.read_text(errors='replace')[-3000:]}")
    finally:
        for p in [server, *procs]:
            if p is not None and p.poll() is None:
                os.killpg(p.pid, signal.SIGTERM)
                try:
                    p.wait(timeout=20)
                except subprocess.TimeoutExpired:
                    os.killpg(p.pid, signal.SIGKILL)
                    p.wait()
        stopped = subprocess.run([PG_SCRATCH, "stop", str(pg), "--rm"], capture_output=True, text=True)
        if stopped.returncode != 0:
            print(f"FAIL: tools/pg-scratch stop: {stopped.stderr.strip()}")
            status = 1
        if status == 0:
            shutil.rmtree(w, ignore_errors=True)
    return status


if __name__ == "__main__":
    sys.exit(main())
