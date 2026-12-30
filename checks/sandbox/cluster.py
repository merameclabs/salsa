#!/usr/bin/env python3
"""Cluster nodes, black-box: two `salsa serve --dev` on one SQLite store (`[store] path`), each with
a state directory of its own (node 2 joined with `salsa node token` and `salsa serve --join`), are
two nodes of one instance.

1. `salsa node list` on either node lists both, up, with their addresses and versions.
2. On each node an agent's SSH session (`salsa-dev mcp call --open dev-ssh`, an `open_key` of each
   node's own: one key is one session in the cluster) and a sandbox target (`salsa sandbox add`);
   on node 1 an agent run (tools/harness/agent-run, the fake vendor), its model's second answer
   held, so that it is running.
3. Node 2 killed (kill -9 of its `salsa serve`) and started again. Then:
   - node 1's session answers its next command, the same session; its run is still running, and
     ends done once the held answer is let go; its sandbox target is still registered;
   - node 2's start closed in the audit log its own session alone (`session.closed`
     `unclean_shutdown`), and removed its own sandbox target alone (`target.removed` `restart`);
     node 1's sessions (the agent's and the run's) have no `session.closed`.
4. The CLIs given node 1's config file (`--config`) and a state directory
   that names no store reach the nodes' store: `salsa target add` and `list`, `salsa user grant`
   and `list`, `salsa audit verify`, and with node 1's state directory (its keys and spool)
   `salsa provider set` and `list` and `salsa recording list`; node 2's recordings list has node 1's
   recording, and node 2 opens it, verified, through node 1 (`cluster_recordings.py` covers the
   rest). With the state directory that isn't a node's, the CLIs of the instance's keys (`salsa
   provider set` and `remove`, `salsa secret set` and `list`, `salsa ca show`) are refused, naming
   why, and write nothing there.
   `salsa agent kill dev` so given ends the dev agent's call on node 2 (a `sleep 30`) within
   2 s, refused `agent_killed` (node 1 can stop its job first: node 2 reads the kill log before
   it answers), and node 2 refuses the agent's next call `agent_killed` within the same 2 s; then
   `salsa agent lift`.
5. Node 2 stopped (SIGTERM): `salsa node list` on node 1 says it is gone, at once.
6. A third node (joined) that starts as if on another machine (`[node] dev_machine`) is refused,
   naming `[store] url`; one (joined) whose clock is 7 s ahead (`[node] dev_clock_offset_s`)
   starts, says so in its log, and `salsa node list` marks its clock.

With `--postgres` (under `tools/pg-scratch run`) the store is that Postgres
database instead (`[store] url`), and the nodes share no file at all: the same holds, but that a
node on another machine starts there, as nodes on more than one machine do, and is listed up.
cluster_join.py and cluster_trust.py take `--postgres` too ([`use_store`]).

Every wait has a deadline. It prints `ok: …` lines, or `FAIL: …` and exits 1.
"""

from __future__ import annotations

import importlib.machinery
import importlib.util
import json
import os
import shutil
import signal
import socket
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
AGENT_RUN = ROOT / "tools/harness/agent-run"


class Fail(Exception):
    pass


# The nodes' store: a SQLite file ([store] path), or with --postgres ([`use_store`]) the database
# tools/pg-scratch run gives its command, SALSA_TEST_POSTGRES_PLAIN ([store] url).
POSTGRES: str | None = None


def use_store(argv: list[str]) -> None:
    """`--postgres`, or nothing: which store this run's nodes share."""
    global POSTGRES
    if argv not in ([], ["--postgres"]):
        raise SystemExit(f"usage: {Path(sys.argv[0]).name} [--postgres]")
    if argv:
        POSTGRES = os.environ.get("SALSA_TEST_POSTGRES_PLAIN")
        if not POSTGRES:
            raise SystemExit("--postgres runs under tools/pg-scratch run, which gives SALSA_TEST_POSTGRES_PLAIN")


def store_table(store: Path) -> str:
    """The nodes' `[store]`: the SQLite file STORE, or the Postgres database."""
    if POSTGRES:
        return f"[store]\nurl = {json.dumps(POSTGRES)}\n"
    return f"[store]\npath = {json.dumps(str(store))}\n"


def sql(store: Path, statement: str) -> list[list[str]]:
    """STATEMENT run on the store as someone with the database would, its rows as text."""
    if POSTGRES:
        p = run("psql", POSTGRES, "-X", "-At", "-F", "\t", "-v", "ON_ERROR_STOP=1", "-c", statement)
        return [line.split("\t") for line in p.stdout.splitlines()]
    import sqlite3
    with sqlite3.connect(store, timeout=10) as db:
        return [[str(v) for v in row] for row in db.execute(statement).fetchall()]


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def wait_for(seconds: float, what: str, test) -> None:
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if test():
            return
        time.sleep(0.1)
    raise Fail(f"{what}: not within {seconds:g} s")


def run(*args: str, check: bool = True, timeout: float = 60, stdin: str | None = None) -> subprocess.CompletedProcess:
    p = subprocess.run(list(args), capture_output=True, text=True, timeout=timeout, input=stdin)
    if check and p.returncode != 0:
        raise Fail(f"{' '.join(args[:4])}… exited {p.returncode}: {(p.stderr or p.stdout)[-800:]}")
    return p


def agent_run_module():
    loader = importlib.machinery.SourceFileLoader("salsa_agent_run", str(AGENT_RUN))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


class Node:
    def __init__(self, w: Path, i: int, store: Path, target: str, extra: str = "", webtransport: str = "off"):
        self.i, self.w = i, w
        # `--webtransport`: on serves QUIC on the node's port too.
        self.webtransport = webtransport
        self.state = w / f"node{i}"
        # Held until the node's first start takes it: the others reach it by this URL.
        self.held = held_port.hold()
        self.port = self.held.port
        self.url = f"https://127.0.0.1:{self.port}"
        self.config = w / f"node{i}.toml"
        self.config.write_text(target + "\n[sandboxes]\ndomains = [\"localhost\"]\n"
                               "cidrs = [\"127.0.0.1/32\", \"::1/128\"]\n\n"
                               f"{store_table(store)}\n[node]\nname = \"n{i}\"\n{extra}")
        self.log = w / f"node{i}.log"
        self.proc: subprocess.Popen | None = None
        # The next start's own arguments (a join's --join TOKEN), used once.
        self.start_args: list[str] = []

    def start(self) -> None:
        self.state.mkdir(mode=0o700, exist_ok=True)
        # Where this start's lines begin: a restart's state directory still has the last start's
        # dev-agent.json, and its listener takes connections before its edge has tidied the store.
        self.since = self.log.stat().st_size if self.log.exists() else 0
        with open(self.log, "ab") as log:
            self.proc = self.held.popen(
                [SALSA, "serve", "--dev", "--listen", f"127.0.0.1:{self.port}", "--state-dir", str(self.state),
                 "--config", str(self.config), "--webtransport", self.webtransport] + self.start_args,
                stdout=log, stderr=log, stdin=subprocess.DEVNULL, start_new_session=True)
        self.start_args = []

    def ready(self) -> None:
        def up():
            if self.proc.poll() is not None:
                raise Fail(f"node {self.i}'s salsa serve ended (exit {self.proc.returncode}): {self.tail()}")
            # salsa serve's startup line, which it prints once its edge is ready: after its start
            # has tidied the store (its sessions closed, its sandbox targets removed).
            with open(self.log, "rb") as log:
                log.seek(self.since)
                return b'"event":"listening"' in log.read()
        wait_for(60, f"node {self.i} listening", up)

    def tail(self) -> str:
        return self.log.read_text(errors="replace")[-1500:] if self.log.exists() else ""

    def kill(self, sig=signal.SIGKILL) -> None:
        """SIG to `salsa serve` (its supervisor's process group), and back once every process of
        the node is gone. The supervisor's exit isn't the node's: its children (the edge, which
        has a copy of the listener, the keys process, the dialer, the adapters and runners) die
        of their death signal after it is reaped, and a thread of one inside a write to the disk
        holds them until the write returns. A start on the node's port before that finds it in
        use."""
        if not self.proc:
            return
        if self.proc.poll() is None:
            os.killpg(self.proc.pid, sig)
            try:
                self.proc.wait(timeout=20)
            except subprocess.TimeoutExpired:
                os.killpg(self.proc.pid, signal.SIGKILL)
                self.proc.wait()
        deadline = time.monotonic() + 20
        while left := session_processes(self.proc.pid):
            if time.monotonic() >= deadline:
                raise Fail(f"node {self.i}'s processes still running 20 s after its salsa serve "
                           f"ended: {left}")
            time.sleep(0.02)


def signal_node(node, sig) -> None:
    """SIG to every process of NODE's `salsa serve` at once: the supervisor, the edge, the keys
    process, the dialer, the adapters and runners, each in a process group of its own, all in the
    session `salsa serve` started. As NODE's machine dies (SIGKILL) or stops (SIGSTOP): a signal to
    `salsa serve`'s process group alone leaves its edge running, or to stop cleanly, its sessions
    closed `shutdown` by itself."""
    for pid, _ in session_processes(node.proc.pid):
        try:
            os.kill(pid, sig)
        except ProcessLookupError:
            pass


def session_processes(sid: int) -> list[tuple[int, str]]:
    """The processes of session SID that haven't exited (pid, command). A process is a zombie as
    soon as its first thread has exited, while its others may still run and hold its files (a
    killed edge its listener): it has exited once no other thread is left."""
    found = []
    for entry in os.listdir("/proc"):
        if not entry.isdigit():
            continue
        try:
            stat = Path(f"/proc/{entry}/stat").read_text()
        except OSError:
            continue
        # The fields after the command's closing parenthesis: state, ppid, pgrp, session.
        fields = stat[stat.rindex(")") + 2:].split()
        if int(fields[3]) != sid:
            continue
        try:
            threads = len(os.listdir(f"/proc/{entry}/task"))
        except OSError:
            continue
        if fields[0] not in ("Z", "X") or threads > 1:
            found.append((int(entry), stat[stat.index("(") + 1:stat.rindex(")")]))
    return found


def nodes(state: Path) -> dict[str, dict]:
    out = json.loads(run(SALSA, "node", "list", "--json", "--state-dir", str(state)).stdout)
    return {n["name"]: n for n in out["nodes"]}


def join_token(state: Path) -> str:
    """A join token from the node whose state directory is STATE (`salsa node token`)."""
    return json.loads(run(SALSA, "node", "token", "--json", "--state-dir", str(state)).stdout)["token"]


def audit(state: Path) -> list[dict]:
    return json.loads(run(SALSA, "audit", "list", "--limit", "0", "--json", "--state-dir", str(state)).stdout)["entries"]


def mcp_shell(node: Node, cmd: str, open_key: str = "salsa-dev-mcp:dev-ssh",
              traceparent: str | None = None) -> tuple[str, str]:
    """An agent's command on dev-ssh through NODE, in the session OPEN_KEY keeps: (handle, output).
    The key is the cluster's, not the node's: an open with a key another
    node's session has reuses that session there. With TRACEPARENT, its calls carry that trace
    context, as a traced MCP client's do."""
    trace = ["--traceparent", traceparent] if traceparent else []
    p = run(SALSA_DEV, "mcp", "call", "--dev", "--state-dir", str(node.state), "--insecure", "--open", "dev-ssh",
            "--open-key", open_key, *trace, "shell_run", json.dumps({"cmd": cmd}), timeout=90)
    handle = next((l.split(": ", 1)[1].split(" ")[0] for l in p.stderr.splitlines() if l.startswith("session_open")), "")
    result = json.loads(p.stdout)
    if result.get("isError"):
        raise Fail(f"node {node.i}'s shell_run answered an error: {p.stdout[-600:]}")
    return handle, result.get("structuredContent", {}).get("head", "")


def api(node: Node, path: str) -> dict:
    """GET PATH of NODE's API, as `--dev`'s browser (the dev user, an admin): the answer's JSON, an
    error's problem details too."""
    request = urllib.request.Request(f"{node.url}{path}", headers={
        "Sec-Fetch-Site": "same-origin", "Origin": node.url})
    try:
        with urllib.request.urlopen(request, timeout=10, context=ssl._create_unverified_context()) as answer:
            return json.loads(answer.read())
    except urllib.error.HTTPError as e:
        return json.loads(e.read() or b"{}")


def session_of(entries: list[dict], handle: str) -> str:
    for e in entries:
        if e["action"] == "session.opened" and (e.get("detail") or {}).get("handle") == handle:
            return e["subject"]
    raise Fail(f"no session.opened has the handle {handle}")


def main() -> int:
    use_store(sys.argv[1:])
    w = Path(tempfile.mkdtemp(prefix="cluster-", dir=os.environ.get("GATE_TMP")))
    procs: list = []
    run_json: Path | None = None
    started: list[Node] = []
    failed_stop, status = False, 1
    try:
        store = w / "shared/salsa.db"
        first = w / "node1"
        first.mkdir(mode=0o700)
        ca = run(SALSA, "ca", "show", "--state-dir", str(first)).stdout
        (w / "user-ca.pub").write_text(ca)
        sshd = subprocess.Popen([SALSA_DEV, "testenv", "sshd", "--json", "--user-ca", str(w / "user-ca.pub"),
                                 "--target", "dev-ssh"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                stdin=subprocess.DEVNULL, text=True, start_new_session=True)
        procs.append(sshd)
        info = json.loads(sshd.stdout.readline())
        target = ("[[target]]\nname = \"dev-ssh\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\n"
                  f"port = {info['port']}\nuser = {json.dumps(info['user'])}\n"
                  f"host_key_sha256 = {json.dumps(info['host_key_sha256'])}\n")
        n1, n2 = Node(w, 1, store, target), Node(w, 2, store, target)
        started += [n1, n2]
        n1.start()
        n1.ready()
        # Node 2 joins with a token from node 1.
        n2.start_args = ["--join", join_token(n1.state)]
        n2.start()
        n2.ready()

        # 1. Both listed, up, from either node's state directory.
        for state in (n1.state, n2.state):
            listed = nodes(state)
            for n in (n1, n2):
                got = listed.get(f"n{n.i}")
                if not got or got["state"] != "serving" or got["address"] != f"127.0.0.1:{n.port}" or not got["version"]:
                    raise Fail(f"salsa node list on {state.name} lists n{n.i} as {got}")
        print("ok: salsa node list on either node lists both, up, with their addresses and versions")

        # 2. A session and a sandbox target on each; a run on node 1, its second answer held.
        h1, out = mcp_shell(n1, "printf ONE")
        h2, _ = mcp_shell(n2, "printf TWO", open_key="node-2")
        if out != "ONE":
            raise Fail(f"node 1's shell answered {out!r}")
        # The sandboxes' address: registered, never dialled, and no one listens on it.
        sandbox_port = free_port()
        for n in (n1, n2):
            run(SALSA, "sandbox", "add", f"sbx-n{n.i}", "--kind", "vnc", "--url", f"tcp://localhost:{sandbox_port}",
                "--state-dir", str(n.state), "--ttl-ms", "600000")
        go = w / "go"
        p = run(sys.executable, "-I", str(AGENT_RUN), "dev-ssh", "say what the host is", "--url", n1.url,
                "--hold", f"1:{go}", "--", "say", "I look.", "shell", "printf CLUSTER-RUN", "done", timeout=120)
        run_json = w / "run.json"
        run_json.write_text(p.stdout)
        run_id = json.loads(p.stdout)["run"]
        A = agent_run_module()

        def run_state() -> str | None:
            status, doc = A.api(n1.url, "GET", "/runs")
            return next((r["state"] for r in doc.get("items", []) if r["id"] == run_id), None)

        wait_for(30, "the run running on node 1, its answer held", lambda: run_state() == "running")
        before = audit(n1.state)
        s1, s2 = session_of(before, h1), session_of(before, h2)
        run_sessions = [e["subject"] for e in before if e["action"] == "session.opened"
                        and e["subject"] not in (s1, s2)]
        print("ok: an agent's session and a sandbox target on each node, and a run on node 1, running")

        # 3. Node 2 killed, and started again.
        n2.kill(signal.SIGKILL)
        n2.start()
        n2.ready()
        h1_again, out = mcp_shell(n1, "printf STILL")
        if (h1_again, out) != (h1, "STILL"):
            raise Fail(f"node 1's session after node 2's kill: {h1_again} answered {out!r}, want {h1} and STILL")
        if run_state() != "running":
            raise Fail(f"node 1's run is {run_state()} after node 2's restart, want running")
        status, targets = A.api(n1.url, "GET", "/targets")
        names = {t["name"] for t in targets.get("items", targets.get("targets", []))}
        if "sbx-n1" not in names or "sbx-n2" in names:
            raise Fail(f"after node 2's restart the targets are {sorted(names)}: want sbx-n1, and no sbx-n2")
        after = audit(n1.state)[len(before):]
        closed = {e["subject"]: (e.get("detail") or {}).get("reason") for e in after if e["action"] == "session.closed"}
        if closed != {s2: "unclean_shutdown"}:
            raise Fail(f"node 2's start closed {closed}: want its own session {s2} alone, unclean_shutdown "
                       f"(node 1's: {s1} and the run's {run_sessions})")
        removed = {e["subject"]: (e.get("detail") or {}).get("reason") for e in after if e["action"] == "target.removed"}
        if removed != {"sbx-n2": "restart"}:
            raise Fail(f"node 2's start removed {removed}: want its own sandbox target sbx-n2 alone, restart")
        go.touch()
        wait_for(60, "node 1's run ending done once its answer is let go", lambda: run_state() == "done")
        print("ok: node 2 killed and started again: node 1's session answers, its run ran on to done, its "
              "sandbox target stayed; node 2 closed its own session alone and removed its own sandbox target alone")

        # 4. The CLIs with --config, and a kill from one that reaches node 2's agent within 2 s.
        bare = w / "bare"
        bare.mkdir(mode=0o700)
        by_config = ["--config", str(n1.config), "--state-dir", str(bare)]
        run(SALSA, "target", "add", "cli-ssh", "--host", "127.0.0.1", "--port", "22", "--user", "dev",
            "--host-key", info["host_key_sha256"], *by_config)
        if "cli-ssh" not in run(SALSA, "target", "list", *by_config).stdout:
            raise Fail("salsa target list --config doesn't list the target salsa target add --config added")
        run(SALSA, "user", "grant", "cli@example.test", "ops", *by_config)
        if "cli@example.test" not in run(SALSA, "user", "list", *by_config).stdout:
            raise Fail("salsa user list --config doesn't list the grant salsa user grant --config made")
        verified = json.loads(run(SALSA, "audit", "verify", "--json", *by_config).stdout)
        if not verified.get("ok") or verified.get("last_seq", 0) < len(before):
            raise Fail(f"salsa audit verify --config: {verified}")
        with_keys = ["--config", str(n1.config), "--state-dir", str(n1.state)]
        run(SALSA, "provider", "set", "cli-p", "--kind", "openai", "--model", "m-1", "--base-url",
            "https://llm.example.test/v1", *with_keys, stdin="sk-" + "c" * 20)
        if "cli-p" not in run(SALSA, "provider", "list", *with_keys).stdout:
            raise Fail("salsa provider list --config doesn't list the provider salsa provider set --config set")
        if s1 not in run(SALSA, "recording", "list", *with_keys).stdout:
            raise Fail(f"salsa recording list --config doesn't list node 1's agent session {s1}")
        # Node 2 lists node 1's recording from the store's index, and opening it there says that
        # node 1 has it, rather than that it isn't there.
        listed = api(n2, "/api/v1/recordings?limit=100")
        if s1 not in [r["id"] for r in listed.get("items", [])]:
            raise Fail(f"node 2's recordings list doesn't list node 1's recording {s1}: {str(listed)[:600]}")
        opened = api(n2, f"/api/v1/recordings/{s1}")
        if opened.get("id") != s1 or not (opened.get("verification") or {}).get("ok"):
            raise Fail(f"node 1's recording {s1} opened at node 2: {opened}")
        print(f"ok: node 2 lists node 1's recording {s1}, and opens it, verified, through node 1")
        # The CLIs that keep the instance's keys in the state directory refuse one that isn't a
        # node's, rather than put a key where no node reads it.
        for keyed in (["provider", "set", "cli-q", "--kind", "openai", "--model", "m-1", "--base-url",
                       "https://llm.example.test/v1"],
                      ["secret", "set", "cli-sec", "--target", "cli-ssh"],
                      ["secret", "list"], ["ca", "show"], ["provider", "remove", "cli-p"]):
            p = run(SALSA, *keyed, *by_config, check=False, stdin="sk-" + "d" * 20)
            if p.returncode == 0 or "isn't a node's state directory" not in p.stderr:
                raise Fail(f"salsa {' '.join(keyed[:2])} --config with a state directory that isn't a node's: "
                           f"exit {p.returncode}, {(p.stderr or p.stdout)[-400:]}")
        if "cli-q" in run(SALSA, "provider", "list", *with_keys).stdout:
            raise Fail("salsa provider set --config with a state directory that isn't a node's set the provider")
        if len(list(bare.iterdir())):
            raise Fail(f"the CLIs given --config wrote in their state directory: {sorted(bare.iterdir())}")
        call = subprocess.Popen([SALSA_DEV, "mcp", "call", "--dev", "--state-dir", str(n2.state), "--insecure",
                                 "--open", "dev-ssh", "--open-key", "node-2", "shell_run",
                                 json.dumps({"cmd": "sleep 30"})],
                                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, start_new_session=True)
        procs.append(call)
        wait_for(30, "node 2's agent's session open, for its sleep 30", lambda: any(
            e["action"] == "session.opened" and e["subject"] not in (s1, s2) + tuple(run_sessions)
            for e in audit(n1.state)[len(before):]) or call.poll() is not None)
        killed_at = time.monotonic()
        run(SALSA, "agent", "kill", "dev", *by_config)
        try:
            out, _ = call.communicate(timeout=10)
        except subprocess.TimeoutExpired:
            raise Fail("salsa agent kill --config didn't end node 2's agent's call within 10 s") from None
        took = time.monotonic() - killed_at
        # Its answer is agent_killed: node 1 applies the kill too, and stops every job the store
        # names for the agent, node 2's among them, which can be before node 2's poll has the
        # kill; node 2 reads the kill log before it answers a job ended so.
        if '"agent_killed"' not in out or took > 2:
            raise Fail(f"node 2's agent's call after salsa agent kill --config ({took:.2f} s): {out[-400:]}")
        after = run(SALSA_DEV, "mcp", "call", "--dev", "--state-dir", str(n2.state), "--insecure", "--open",
                    "dev-ssh", "--open-key", "node-2", "shell_run", json.dumps({"cmd": "true"}),
                    check=False).stdout
        if '"agent_killed"' not in after or time.monotonic() - killed_at > 2:
            raise Fail(f"node 2 took the agent's next call after salsa agent kill --config "
                       f"({time.monotonic() - killed_at:.2f} s): {after[-400:]}")
        run(SALSA, "agent", "lift", "dev", *by_config)
        print(f"ok: the CLIs given --config reach the store (target add and list, user grant, audit verify, "
              f"provider, recording list), and those of the instance's keys refuse a state directory that isn't "
              f"a node's; salsa agent kill so given ended node 2's agent's call in {took:.2f} s")

        # 5. Node 2 stopped: gone at once.
        n2.kill(signal.SIGTERM)
        gone = nodes(n1.state)["n2"]
        if gone["state"] != "gone" or nodes(n1.state)["n1"]["state"] != "serving":
            raise Fail(f"node 2 stopped is listed {gone}, want gone (and n1 up)")
        print("ok: node 2 stopped: salsa node list on node 1 says it is gone, at once")

        # 6. Another machine is refused on SQLite, and starts on Postgres; a clock 7 s ahead starts
        # and says so.
        other = Node(w, 3, store, target, "dev_machine = \"elsewhere\"\n")
        started.append(other)
        other.start_args = ["--join", join_token(n1.state)]
        other.start()
        if POSTGRES:
            other.ready()
            n3 = nodes(n1.state).get("n3")
            if not n3 or n3["state"] != "serving":
                raise Fail(f"a node on another machine, on Postgres, is listed {n3}: want up")
            other.kill(signal.SIGTERM)
        else:
            try:
                other.proc.wait(timeout=60)
            except subprocess.TimeoutExpired:
                raise Fail("a node on another machine started on the SQLite store") from None
            if "[store] url" not in other.tail() or "another machine" not in other.tail():
                raise Fail(f"the node on another machine wasn't refused naming [store] url: {other.tail()}")
        skewed = Node(w, 4, store, target, "dev_clock_offset_s = 7\n")
        started.append(skewed)
        skewed.start_args = ["--join", join_token(n1.state)]
        skewed.start()
        skewed.ready()
        if "s ahead of the store's" not in skewed.tail():
            raise Fail(f"node 4, its clock 7 s ahead, didn't say so at its start: {skewed.tail()}")
        n4 = nodes(n1.state)["n4"]
        if not n4["clock_skewed"] or not 6000 <= n4["clock_offset_ms"] <= 8000 or nodes(n1.state)["n1"]["clock_skewed"]:
            raise Fail(f"salsa node list has n4 {n4}: want its clock marked, about 7 s ahead (and n1's not)")
        print(f"ok: a node on another machine {'starts on Postgres, listed up' if POSTGRES else 'is refused naming [store] url'}; "
              "one whose clock is 7 s ahead says so at its start and in salsa node list")
        status = 0
    except Fail as e:
        print(f"FAIL: {e}")
        for n in started:
            print(f"--- node {n.i}'s log, its end:\n{n.tail()}")
    finally:
        # agent-run --stop exits 1 when part of the stop failed: that fails the check too.
        if run_json and run_json.exists():
            stop = subprocess.run([sys.executable, "-I", str(AGENT_RUN), "--stop", str(run_json), "--rm"],
                                  capture_output=True, text=True, timeout=120)
            if stop.returncode != 0:
                print(f"FAIL: agent-run --stop exited {stop.returncode}: {(stop.stderr or stop.stdout)[-800:]}")
                failed_stop = True
        for n in started:
            n.kill(signal.SIGTERM)
        for p in procs:
            try:
                os.killpg(p.pid, signal.SIGTERM)
                p.wait(timeout=10)
            except (ProcessLookupError, subprocess.TimeoutExpired):
                pass
        shutil.rmtree(w, ignore_errors=True)
    return 1 if failed_stop else status


if __name__ == "__main__":
    sys.exit(main())
