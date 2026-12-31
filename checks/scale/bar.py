#!/usr/bin/env python3
"""The bar (5,000 computers, 2,000 live sessions and 1,000 agent runs on about ten nodes), measured
on the reference machine. Three release `salsa serve --dev` nodes on one Postgres
(`tools/pg-scratch start`, `[store] url`; nodes 2 and 3 joined with tokens) behind the harness's
front, the instance seeded as the bar has it (`salsa-dev seed`: 5,000 targets in 200 folders, 500
people, 50,000 recordings, 2,000,000 audit entries, 2,000 live sessions and 1,000 runs going), a
test sshd (`dev-ssh`) and a test VNC desktop (`desk`).

Each part prints what it measured as one JSON object (the measure lines' metrics read it); its
progress goes to stderr.

- `idle` (`scale.idle`): the whole cluster with nobody using it, over a window each, on the empty
  instance, then seeded (the nodes started again on it), then with `--clients` simulated computers
  linked (`salsa-dev fleet`, through the front): for each node its CPU (every process of its
  `salsa serve`), its memory (their PSS) and its store calls a second (`GET /api/dev/clients`), and
  Postgres's transactions and rows read a second (`pg_stat_database`, `pg_stat_user_tables` and
  `_indexes`) and its CPU and memory.
- `pages` (`scale.pages`): on the seeded instance, each list's first page as the app asks for it
  (targets, the admin's targets, a folder's, Live, runs, recordings, the audit log, the Inbox's
  three), timed through node 1, and the rows Postgres read for it: its tables' rows read over a
  burst of requests, less what the idle cluster reads meanwhile, over the requests.
- `capacity` (`scale.capacity`): `[budget] desktops = 4` on each node. Node 1 alone carries 4
  desktops (people's, on `desk`, through the front) and refuses the fifth `at_capacity`; node 2
  joins, and 4 more open, on it; node 3, and 4 more. Each desktop's first frame, timed: those
  placed on another node than the one the front gave them against those placed at home.
- `bar` (`just scale`): all of it on one cluster, and then the sessions the box carries
  (`--terminals` people's terminals, `--agents` agents' terminals, `--desktops` desktops on the
  simulated computers, `--runs` fake-provider runs held running), a window with each, so that each
  class's CPU, memory and store calls a second for each session or run show; a run waiting with a
  check every 2 s (each check opens a session to its target: runs/mod.rs, `check`); and what the
  relay adds to a keystroke and to an agent's `observe` (`salsa-dev bench relay`), with all that
  open. `--write` puts the JSON in docs/reports/scale.json and its tables in docs/reports/scale.md,
  between its `scale-bar` marks.
- `waiting` (`scale.waiting`): on the seeded instance, with a person's terminal held open (the
  access sweep reads every open session's access each second, on every node, as at the bar), three
  runs waiting with a check every 2 s each: what each check costs (its session kept from a check to
  the next); then a crowd of runs through node 1 that want more checks a second than its share of
  `[limits] run_checks_per_s` (`CHECKS_PER_S` here, over the three nodes): the checks it makes a
  second, and the runs whose check waited its turn. With `--write` it puts its part in
  docs/reports/scale.json and scale.md, the rest kept.
- `turns` (`scale.turns`): on the empty instance with `TURN_RUNS` simulated computers linked, as
  many runs, each looking at its computer's desktop every `TURN_PACE` s (a screenshot a turn, the
  fake model pacing its answers): what a running run's turn costs the store, by Postgres's own count
  of its statements (`pg_stat_statements`, which tools/pg-scratch loads) and of its reads of the
  targets' table, over two windows against two without them, a person's terminal held on each node
  in both.
  With `--write`, as `waiting`.

Every wait has a deadline. `--keep DIR` leaves the nodes' logs there. A failure prints `FAIL: …`
and exits 1.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import contextlib
import importlib.machinery
import importlib.util
import json
import os
import re
import resource
import shutil
import signal
import ssl
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent


def load(name: str, path: Path):
    loader = importlib.machinery.SourceFileLoader(name, str(path))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


C = load("salsa_cluster_check", HERE.parent / "sandbox/cluster.py")
Fail, run, wait_for, SALSA, SALSA_DEV, ROOT = C.Fail, C.run, C.wait_for, C.SALSA, C.SALSA_DEV, C.ROOT
TLS = ssl._create_unverified_context()
TICK = os.sysconf("SC_CLK_TCK")
PG_SCRATCH = ROOT / "tools/pg-scratch"
REPORT_JSON = ROOT / "docs/reports/scale.json"
REPORT_MD = ROOT / "docs/reports/scale.md"
BEGIN, END = "<!-- scale-bar: begin (just scale writes this part) -->", "<!-- scale-bar: end -->"

# The bar's instance.
SEED = ["--targets", "5000", "--folders", "200", "--people", "500", "--recordings", "50000",
        "--audit", "2000000", "--live", "2000", "--runs", "1000", "--ended-runs", "200"]
PAGE = 50
DESKTOPS_A_NODE = 4


def say(*what) -> None:
    print(*what, file=sys.stderr, flush=True)


def load_avg() -> float:
    return round(os.getloadavg()[0], 1)


# --- Processes ------------------------------------------------------------------------------------

def ticks_of(pid: int) -> int | None:
    try:
        stat = Path(f"/proc/{pid}/stat").read_text()
    except OSError:
        return None
    fields = stat[stat.rindex(")") + 2:].split()
    return int(fields[11]) + int(fields[12])


def pss_kb(pid: int) -> int:
    """Its PSS; or, for a process that isn't dumpable (a sandboxed one: its smaps are its own), its
    RSS, which counts the pages it shares in whole (as 00.perf counts such a process)."""
    try:
        for line in Path(f"/proc/{pid}/smaps_rollup").read_text().splitlines():
            if line.startswith("Pss:"):
                return int(line.split()[1])
    except OSError:
        pass
    try:
        for line in Path(f"/proc/{pid}/status").read_text().splitlines():
            if line.startswith("VmRSS:"):
                return int(line.split()[1])
    except OSError:
        pass
    return 0


def role_of(pid: int) -> str:
    """What the process is: salsa's own by their arguments (`salsa serve`, `salsa edge`, an
    adapter…), anything else by its name."""
    try:
        argv = Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")
        words = [a.decode(errors="replace") for a in argv if a and not a.startswith(b"-")]
        if words and Path(words[0]).name == "salsa":
            return " ".join(["salsa"] + words[1:2])
        return Path(words[0]).name if words else "?"
    except OSError:
        return "?"


def children_of(parent: int) -> list[int]:
    found = []
    for entry in os.listdir("/proc"):
        if entry.isdigit():
            try:
                stat = Path(f"/proc/{entry}/stat").read_text()
            except OSError:
                continue
            if int(stat[stat.rindex(")") + 2:].split()[1]) == parent:
                found.append(int(entry))
    return found


class Usage:
    """The CPU ticks of a set of processes at a moment, each by its pid, and their PSS."""

    def __init__(self, pids: list[int]):
        self.at = time.monotonic()
        self.ticks = {p: t for p in pids if (t := ticks_of(p)) is not None}
        # By the process's name (salsa's are named by what they are: the edge, keys, a dialer…).
        self.by_name: dict[str, int] = {}
        for p in self.ticks:
            name = role_of(p)
            self.by_name[name] = self.by_name.get(name, 0) + pss_kb(p)
        self.pss_kb = sum(self.by_name.values())

    def cpu_pct_since(self, before: "Usage") -> float:
        """% of one CPU over the time between: each process's ticks since BEFORE (all of a new one's)."""
        used = sum(t - before.ticks.get(p, 0) for p, t in self.ticks.items())
        return round(100 * used / TICK / (self.at - before.at), 2)


# --- Postgres --------------------------------------------------------------------------------------

class Postgres:
    """A throwaway Postgres (tools/pg-scratch start), the nodes' store."""

    def __init__(self, d: Path):
        self.dir = d
        out = run(str(PG_SCRATCH), "start", str(d), timeout=180).stdout
        self.url = out.strip().splitlines()[-1]
        self.postmaster = int((d / "data/postmaster.pid").read_text().splitlines()[0])

    def sql(self, statement: str) -> list[list[str]]:
        p = run("psql", self.url, "-X", "-At", "-F", "\t", "-v", "ON_ERROR_STOP=1", "-c", statement, timeout=120)
        return [line.split("\t") for line in p.stdout.splitlines()]

    def pids(self) -> list[int]:
        return [self.postmaster] + children_of(self.postmaster)

    def counters(self) -> dict:
        """The database's transactions and, by table, the rows read: a sequential scan's rows and
        an index scan's entries (each index's `idx_tup_read`, which an index-only scan counts too)."""
        rows = self.sql(
            "SELECT 'xacts', xact_commit + xact_rollback FROM pg_stat_database WHERE datname = current_database() "
            "UNION ALL SELECT t.relname, t.seq_tup_read + coalesce((SELECT sum(i.idx_tup_read) FROM "
            "pg_stat_user_indexes i WHERE i.relid = t.relid), 0) FROM pg_stat_user_tables t")
        out = {name: int(v) for name, v in rows}
        return {"xacts": out.pop("xacts"), "tables": out}

    def stop(self) -> None:
        run(str(PG_SCRATCH), "stop", str(self.dir), "--rm", check=False, timeout=120)


def rows_between(before: dict, after: dict) -> dict[str, int]:
    return {t: n - before["tables"].get(t, 0) for t, n in after["tables"].items()
            if n - before["tables"].get(t, 0) > 0}


# Stats a backend has gathered reach pg_stat_* when its transaction ends at least a second after
# its last report, or 10 s after it went idle (PGSTAT_IDLE_INTERVAL): a window's counts are read
# after that.
STATS_SETTLE = 11.5


# --- The cluster -----------------------------------------------------------------------------------

class Cluster:
    def __init__(self, w: Path, pg: Postgres, extra: str = "", nodes: int = 3):
        self.w, self.pg = w, pg
        C.POSTGRES = pg.url
        self.procs: list[subprocess.Popen] = []
        self.nodes: list = []
        self.front = None
        try:
            first = w / "node1"
            first.mkdir(mode=0o700)
            (w / "user-ca.pub").write_text(run(SALSA, "ca", "show", "--state-dir", str(first)).stdout)
            sshd = self.spawn([SALSA_DEV, "testenv", "sshd", "--json", "--user-ca", str(w / "user-ca.pub"),
                               "--target", "dev-ssh"])
            vnc = self.spawn([SALSA_DEV, "testenv", "vnc", "--json", "--size", "640x480"])
            self.sshd = json.loads(sshd.stdout.readline())
            desk = json.loads(vnc.stdout.readline())
            target = ("[[target]]\nname = \"dev-ssh\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\n"
                      f"port = {self.sshd['port']}\nuser = {json.dumps(self.sshd['user'])}\n"
                      f"host_key_sha256 = {json.dumps(self.sshd['host_key_sha256'])}\n\n"
                      f"[[target]]\nname = \"desk\"\nkind = \"vnc\"\nhost = \"127.0.0.1\"\nport = {desk['port']}\n")
            self.nodes = [C.Node(w, i, w / "unused.db", target, extra) for i in range(1, nodes + 1)]
        except BaseException:
            # Its testenvs, which the caller, with no cluster, can't stop.
            self.stop()
            raise

    def spawn(self, args: list[str]) -> subprocess.Popen:
        p = subprocess.Popen(args, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL,
                             text=True, start_new_session=True)
        self.procs.append(p)
        return p

    def start(self, i: int) -> None:
        """Node I started: the first as it is, the others joined with a token from node 1's."""
        n = self.nodes[i - 1]
        if i > 1 and not (n.state / "node").exists():
            n.start_args = ["--join", C.join_token(self.nodes[0].state)]
        n.start()
        n.ready()

    def up(self, count: int | None = None) -> None:
        for i in range(1, (count or len(self.nodes)) + 1):
            self.start(i)
        cluster = load("salsa_harness_cluster", ROOT / "tools/harness/cluster")
        self.front = cluster.Front(0, [n.port for n in self.nodes])
        self.front_port = self.front.port
        threading.Thread(target=self.front.serve_forever, daemon=True).start()
        self.front_url = f"https://127.0.0.1:{self.front_port}"

    def restart(self) -> None:
        """Every node stopped (SIGTERM) and started again on its state directory and port."""
        for n in self.nodes:
            n.kill(signal.SIGTERM)
        for i in range(1, len(self.nodes) + 1):
            self.nodes[i - 1].start()
            self.nodes[i - 1].ready()

    def running(self) -> list:
        return [n for n in self.nodes if n.proc and n.proc.poll() is None]

    def store_calls(self, n) -> int:
        with urllib.request.urlopen(f"{n.url}/api/dev/clients", timeout=10, context=TLS) as r:
            return json.loads(r.read())["store_calls"]

    def stop(self) -> None:
        for n in self.nodes:
            if n.proc and n.proc.poll() is None:
                try:
                    n.kill(signal.SIGTERM)
                except Fail as e:
                    say(e)
        if self.front:
            self.front.close()
        for p in self.procs:
            if p.poll() is None:
                os.killpg(p.pid, signal.SIGTERM)
                p.wait(timeout=30)


def window(cl: Cluster, seconds: float, what: str) -> dict:
    """The cluster over SECONDS: each node's CPU (% of one CPU), PSS (MB) and store calls a second;
    Postgres's CPU, PSS, transactions and rows read a second (its busiest tables named)."""
    say(f"window: {what}, {seconds:g} s (load {load_avg()})")
    nodes = cl.running()
    load_at = load_avg()
    pg0 = cl.pg.counters()
    calls0 = {n.i: cl.store_calls(n) for n in nodes}
    use0 = {n.i: Usage([p for p, _ in C.session_processes(n.proc.pid)]) for n in nodes}
    pguse0 = Usage(cl.pg.pids())
    time.sleep(seconds)
    use1 = {n.i: Usage([p for p, _ in C.session_processes(n.proc.pid)]) for n in nodes}
    pguse1 = Usage(cl.pg.pids())
    calls1 = {n.i: cl.store_calls(n) for n in nodes}
    t = use1[nodes[0].i].at - use0[nodes[0].i].at
    # What the backends did in the window reaches the counters within STATS_SETTLE; the window's
    # rate is read over that much longer, which the same settle at its start makes even.
    time.sleep(STATS_SETTLE)
    pg1 = cl.pg.counters()
    span = t + STATS_SETTLE
    rows = rows_between(pg0, pg1)
    out = {
        "what": what, "seconds": round(t, 1), "load": [load_at, load_avg()],
        "nodes": {f"n{n.i}": {
            "cpu_pct": use1[n.i].cpu_pct_since(use0[n.i]),
            "pss_mb": round(use1[n.i].pss_kb / 1024, 1),
            "processes": len(use1[n.i].ticks),
            "pss_mb_by_process": {k: round(v / 1024, 1) for k, v in sorted(use1[n.i].by_name.items(), key=lambda kv: -kv[1])[:6]},
            "store_calls_per_s": round((calls1[n.i] - calls0[n.i]) / t, 2),
        } for n in nodes},
        "postgres": {
            "cpu_pct": pguse1.cpu_pct_since(pguse0),
            "pss_mb": round(pguse1.pss_kb / 1024, 1),
            # Less this window's own two reads of the counters.
            "xacts_per_s": round(max(0, pg1["xacts"] - pg0["xacts"] - 2) / span, 2),
            "rows_read_per_s": round(sum(rows.values()) / span, 1),
            "busiest": {k: round(v / span, 1) for k, v in sorted(rows.items(), key=lambda kv: -kv[1])[:5]},
            "tables": {k: round(v / span, 1) for k, v in rows.items() if v / span >= 0.1},
        },
    }
    out["total"] = {
        "cpu_pct": round(sum(v["cpu_pct"] for v in out["nodes"].values()), 2),
        "pss_mb": round(sum(v["pss_mb"] for v in out["nodes"].values()), 1),
        "store_calls_per_s": round(sum(v["store_calls_per_s"] for v in out["nodes"].values()), 2),
    }
    say(f"  {json.dumps(out['total'])} postgres {json.dumps(out['postgres'])}")
    return out


# --- Requests --------------------------------------------------------------------------------------

def get(url: str, path: str, timeout: float = 30) -> tuple[int, dict, float]:
    """GET PATH as `--dev`'s browser (the dev user, an admin): (status, JSON, seconds)."""
    request = urllib.request.Request(f"{url}{path}", headers={"Sec-Fetch-Site": "same-origin", "Origin": url})
    t = time.monotonic()
    try:
        with urllib.request.urlopen(request, timeout=timeout, context=TLS) as answer:
            body, status = answer.read(), answer.status
    except urllib.error.HTTPError as e:
        body, status = e.read(), e.code
    took = time.monotonic() - t
    try:
        doc = json.loads(body or b"{}")
    except ValueError:
        doc = {"text": body[:300].decode(errors="replace")}
    return status, doc, took


def post(url: str, path: str, body: dict) -> tuple[int, dict]:
    request = urllib.request.Request(f"{url}{path}", data=json.dumps(body).encode(), method="POST", headers={
        "Sec-Fetch-Site": "same-origin", "Origin": url, "Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(request, timeout=30, context=TLS) as answer:
            return answer.status, json.loads(answer.read() or b"{}")
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read() or b"{}")


def seed(cl: Cluster) -> dict:
    say(f"seeding the bar's instance: {' '.join(SEED)}")
    t = time.monotonic()
    p = run(SALSA_DEV, "seed", "--state-dir", str(cl.nodes[0].state), *SEED, timeout=1800)
    said = json.loads(p.stdout)
    took = round(time.monotonic() - t, 1)
    # What a database in service has by then: autovacuum's ANALYZE of the tables that grew
    # (pg-scratch turns autovacuum off), without which the planner scans a table it thinks is empty.
    cl.pg.sql("ANALYZE")
    say(f"  seeded in {took} s")
    return {"seconds": took, "targets": said["targets"], "people": said["people"], "folders": said["folders"],
            "recordings": said["recordings"], "live": said["live"], "runs": said["runs"],
            "audit": (said.get("audit") or {}).get("entries")}


# --- The fleet ------------------------------------------------------------------------------------

class Fleet:
    def __init__(self, cl: Cluster, n: int):
        self.n = n
        key = run(SALSA, "target", "key", "add", "fleet", "--offers", "desktop", "--cap", str(n), "--per-minute",
                  "10000", "--state-dir", str(cl.nodes[0].state)).stdout.splitlines()[0].strip()
        self.out, self.err = cl.w / "fleet.out", cl.w / "fleet.err"
        with open(self.out, "wb") as out, open(self.err, "wb") as err:
            self.proc = subprocess.Popen(
                [SALSA_DEV, "fleet", "--url", cl.front_url, "--key", key, "--clients", str(n), "--every", "1",
                 "--enrol-at-once", "16"], stdout=out, stderr=err, stdin=subprocess.DEVNULL, start_new_session=True)

    def last(self) -> dict:
        if self.proc.poll() is not None:
            raise Fail(f"salsa-dev fleet exited {self.proc.returncode}: {self.err.read_text()[-600:]}")
        for line in reversed(self.out.read_text(errors="replace").splitlines()):
            try:
                return json.loads(line)
            except ValueError:
                continue
        return {}

    def stop(self) -> None:
        if self.proc.poll() is None:
            os.killpg(self.proc.pid, signal.SIGTERM)
            self.proc.wait(timeout=60)


def link_fleet(cl: Cluster, n: int) -> tuple[Fleet, dict]:
    say(f"linking {n} simulated computers through the front")
    t = time.monotonic()
    fleet = Fleet(cl, n)
    try:
        wait_for(600, f"{n} clients linked", lambda: fleet.last().get("linked") == n)
    except BaseException:
        fleet.stop()
        raise
    took = round(time.monotonic() - t, 1)
    spread = {node: int(c) for node, c in cl.pg.sql("SELECT node, count(*) FROM client_links GROUP BY node")}
    cl.pg.sql("ANALYZE")  # as after the seed
    say(f"  linked in {took} s: {spread}")
    return fleet, {"clients": n, "linked_s": took, "spread": spread}


# --- The parts -----------------------------------------------------------------------------------

def idle(cl: Cluster, args, result: dict) -> Fleet:
    """The idle cluster, empty, seeded and with links: returns the fleet, still linked."""
    time.sleep(args.settle)
    result["empty"] = window(cl, args.window, "empty, idle")
    result["seed"] = seed(cl)
    say("the nodes started again on the seeded instance")
    t = time.monotonic()
    cl.restart()
    result["restart_s"] = round(time.monotonic() - t, 1)
    time.sleep(args.settle)
    result["seeded"] = window(cl, args.window, "seeded, idle")
    fleet, linked = link_fleet(cl, args.clients)
    result["fleet"] = linked
    time.sleep(args.settle)
    result["links"] = window(cl, args.window, f"seeded, {args.clients} idle links")
    e, s, l = result["empty"], result["seeded"], result["links"]
    growth = {
        "store_calls_per_s": round(s["total"]["store_calls_per_s"] - e["total"]["store_calls_per_s"], 2),
        "store_calls_ratio": round(s["total"]["store_calls_per_s"] / max(e["total"]["store_calls_per_s"], 0.01), 2),
        "cpu_pct": round(s["total"]["cpu_pct"] - e["total"]["cpu_pct"], 2),
        "pss_mb": round(s["total"]["pss_mb"] - e["total"]["pss_mb"], 1),
        "pg_xacts_per_s": round(s["postgres"]["xacts_per_s"] - e["postgres"]["xacts_per_s"], 2),
        "pg_rows_read_per_s": round(s["postgres"]["rows_read_per_s"] - e["postgres"]["rows_read_per_s"], 1),
    }
    # Of which the runs' (`Store::nodes()` counts the runs going: their rows and their heads', read
    # whole), and the rest, which nothing seeded should move.
    runs_tables = ("runs", "run_heads")
    runs_part = sum(s["postgres"]["tables"].get(t, 0) - e["postgres"]["tables"].get(t, 0) for t in runs_tables)
    growth["pg_rows_read_per_s_runs"] = round(runs_part, 1)
    growth["pg_rows_read_per_s_other"] = round(growth["pg_rows_read_per_s"] - runs_part, 1)
    result["growth"] = growth
    per_node = []
    for name, v in l["nodes"].items():
        held = linked["spread"].get(name, 0)
        if held:
            per_node.append((v["pss_mb"] - s["nodes"][name]["pss_mb"]) * 1024 / held)
    links = args.clients / 1000
    result["link"] = {
        "kb": round(statistics.mean(per_node), 1) if per_node else None,
        "cpu_pct_per_1000": round((l["total"]["cpu_pct"] - s["total"]["cpu_pct"]) / links, 2),
        "store_calls_per_s_per_1000": round((l["total"]["store_calls_per_s"] - s["total"]["store_calls_per_s"]) / links, 2),
        "pg_rows_read_per_s_per_1000": round((l["postgres"]["rows_read_per_s"] - s["postgres"]["rows_read_per_s"]) / links, 1),
    }
    say(f"idle: growth {json.dumps(growth)}; a link {json.dumps(result['link'])}")
    return fleet


# Each list's first page, as the app asks for it.
LISTS = [
    ("targets", f"/api/v1/targets?limit={PAGE}", "a person's targets (the dev user may use all 5,000)"),
    ("admin_targets", f"/api/v1/admin/targets?limit={PAGE}", "the admin's targets"),
    ("folder", f"/api/v1/targets?group=site-1&deep=true&limit={PAGE}", "a site's targets, its subfolders' too (1,250)"),
    ("live", f"/api/v1/live-sessions?limit={PAGE}", "Live (2,000 sessions)"),
    ("runs", f"/api/v1/runs?limit={PAGE}", "the person's runs (200 ended; 1,000 going are others')"),
    ("recordings", f"/api/v1/recordings?limit={PAGE}", "recordings (50,000)"),
    ("audit", f"/api/v1/audit?limit={PAGE}", "the audit log (2,000,000)"),
    ("inbox_approvals", f"/api/v1/me/approvals?limit={PAGE}", "the Inbox: calls held for the person"),
    ("inbox_waiting", "/api/v1/me/waiting", "the Inbox: the person's runs waiting"),
    ("inbox_sessions", f"/api/v1/me/agent-sessions?limit={PAGE}", "the Inbox: the person's agents' sessions"),
]


def items_of(doc: dict) -> int:
    for k in ("items", "entries", "sessions", "runs", "approvals", "targets"):
        if isinstance(doc.get(k), list):
            return len(doc[k])
    return 0


def pages(cl: Cluster, args, result: dict) -> None:
    """Each list's first page, timed through node 1, and the rows Postgres read for it."""
    url = cl.nodes[0].url
    # What the idle cluster reads meanwhile, a second, by table: subtracted from each burst's. The
    # nodes' own reads are whole scans now and then (thousands of rows at once), so a burst is long
    # (--requests) and its rows over it are rounded: the rows it read are good to a few tens.
    say(f"pages: the idle cluster's reads over {args.window:g} s")
    b0 = cl.pg.counters()
    t0 = time.monotonic()
    time.sleep(args.window + STATS_SETTLE)
    background = rows_between(b0, cl.pg.counters())
    bg_span = time.monotonic() - t0
    out = {"background_rows_per_s": round(sum(background.values()) / bg_span, 1),
           "background": {k: round(v / bg_span, 1) for k, v in sorted(background.items(), key=lambda kv: -kv[1])[:6]},
           "lists": {}}
    for name, path, what in LISTS:
        for _ in range(3):
            status, doc, _ = get(url, path)
            if status != 200:
                raise Fail(f"GET {path}: {status} {json.dumps(doc)[:400]}")
        time.sleep(STATS_SETTLE)
        c0 = cl.pg.counters()
        t = time.monotonic()
        took = []
        for _ in range(args.requests):
            status, doc, s = get(url, path)
            if status != 200:
                raise Fail(f"GET {path}: {status} {json.dumps(doc)[:400]}")
            took.append(s * 1000)
        time.sleep(STATS_SETTLE)
        span = time.monotonic() - t
        read = rows_between(c0, cl.pg.counters())
        # By table, less the background over the burst. What is left under 5 rows a request, or
        # under 15% of what the background read of that table a request, is its jitter: the
        # nodes' scans of a table come whole, one more or less in a burst.
        bg = {k: background.get(k, 0) * span / bg_span / args.requests for k in read}
        each = {k: (v / args.requests - bg[k]) for k, v in read.items()}
        each = {k: round(v) for k, v in sorted(each.items(), key=lambda kv: -kv[1]) if v >= max(5, 0.15 * bg[k])}
        took.sort()
        out["lists"][name] = {
            "what": what, "path": path, "items": items_of(doc), "requests": args.requests,
            "p50_ms": round(statistics.median(took), 2), "p95_ms": round(took[int(0.95 * (len(took) - 1))], 2),
            "rows_per_request": sum(each.values()), "tables": each, "load": load_avg(),
        }
        say(f"  {name}: {out['lists'][name]['items']} items, p50 {out['lists'][name]['p50_ms']} ms, "
            f"{out['lists'][name]['rows_per_request']} rows read {out['lists'][name]['tables']}")
    lists = out["lists"].values()
    out["most_rows"] = max(v["rows_per_request"] for v in lists)
    out["worst_p50_ms"] = max(v["p50_ms"] for v in lists)
    result["pages"] = out


class Desktop:
    """A desktop on TARGET through URL, held until ended: `salsa-dev probe desktop`."""

    def __init__(self, w: Path, name: str, url: str, target: str = "desk", hold_ms: int = 600_000):
        self.name, self.session_file = name, w / f"{name}.session"
        self.out, self.err = w / f"{name}.json", w / f"{name}.err"
        with open(self.out, "wb") as out, open(self.err, "wb") as err:
            self.proc = subprocess.Popen(
                [SALSA_DEV, "probe", "desktop", "--url", url.replace("https://", "wss://") + "/swp", "--insecure",
                 "--target", target, "--hold-ms", str(hold_ms), "--session-file", str(self.session_file)],
                stdout=out, stderr=err, stdin=subprocess.DEVNULL, start_new_session=True)
        self.session = ""

    def opened(self) -> str:
        def up():
            if self.session_file.exists() and self.session_file.read_text().strip():
                return True
            if self.proc.poll() is not None:
                raise Fail(f"desktop {self.name} ended before it opened: {self.err.read_text()[-600:]} "
                           f"{self.out.read_text()[-600:]}")
            return False
        wait_for(60, f"desktop {self.name} opened", up)
        self.session = json.loads(self.session_file.read_text())["session_id"]
        return self.session

    def summary(self) -> dict:
        """Its summary, once ended (an admin's end, or SIGTERM)."""
        try:
            self.proc.wait(timeout=60)
        except subprocess.TimeoutExpired:
            raise Fail(f"desktop {self.name}'s probe didn't end")
        try:
            return json.loads(self.out.read_text())
        except ValueError:
            raise Fail(f"desktop {self.name}'s probe printed no summary: {self.err.read_text()[-400:]}")

    def stop(self) -> None:
        if self.proc.poll() is None:
            os.killpg(self.proc.pid, signal.SIGTERM)
            self.proc.wait(timeout=30)


def refused(url: str) -> bool:
    p = run(SALSA_DEV, "probe", "desktop", "--url", url.replace("https://", "wss://") + "/swp", "--insecure",
            "--target", "desk", "--expect-error", "at_capacity", check=False, timeout=60)
    return p.returncode == 0


def node_of(pg: Postgres, session: str) -> str:
    if not re.fullmatch(r"[A-Za-z0-9_-]+", session):
        raise Fail(f"not a session id: {session!r}")
    rows: list = []

    def placed() -> bool:
        rows[:] = pg.sql(f"SELECT node FROM session_nodes WHERE session = '{session}'")
        return bool(rows)
    wait_for(10, f"the store placing {session}", placed)
    return rows[0][0]


def capacity(w: Path, pg: Postgres, args, result: dict) -> None:
    """One node carries 4 desktops, two 8, three 12; placed elsewhere, as at home."""
    w.mkdir()
    cl = Cluster(w, pg, f"\n[budget]\ndesktops = {DESKTOPS_A_NODE}\n")
    desktops: list[Desktop] = []
    try:
        out = {"desktops_a_node": DESKTOPS_A_NODE, "carried": {}, "refused_after": {}, "placed": {}}
        cl.up(1)
        for count in (1, 2, 3):
            if count > 1:
                cl.start(count)

            def roomy() -> bool:
                listed = C.nodes(cl.nodes[0].state)
                node = listed.get(f"n{count}", {})
                return node.get("state") == "serving" and node.get("room", {}).get("desktops") == DESKTOPS_A_NODE
            wait_for(30, f"node {count} serving with {DESKTOPS_A_NODE} desktops of room", roomy)
            # As many as open through the front, until one is refused at_capacity.
            while len(desktops) < DESKTOPS_A_NODE * 3 + 1:
                if refused(cl.front_url):
                    break
                d = Desktop(w, f"d{len(desktops) + 1}", cl.front_url)
                desktops.append(d)
                d.opened()
                out["placed"][d.session] = node_of(pg, d.session)
            out["carried"][("one", "two", "three")[count - 1]] = len(desktops)
            say(f"capacity: {count} node(s) carry {len(desktops)} desktops, the next refused at_capacity")
        # Each ended, through node 1 (an admin's end): each had its frames, wherever it was placed.
        for d in desktops:
            status, _ = post(cl.nodes[0].url, f"/api/v1/admin/live-sessions/{d.session}/end", {})
            if status not in (200, 204):
                raise Fail(f"ending {d.session}: {status}")
        frames = []
        for d in desktops:
            s = d.summary()
            frames.append(s.get("frames", 0))
            if not s.get("frames"):
                raise Fail(f"desktop {d.name} on {out['placed'][d.session]} had no frame: {json.dumps(s)[:400]}")
        desktops.clear()
        # Then the two timed alike, in turn, node 1 full (its 4 held): a desktop through node 1,
        # which places it on another node and relays it, and one through node 2 itself, at home there.
        home, away = [], []
        for k in range(DESKTOPS_A_NODE):
            d = Desktop(w, f"fill{k}", cl.nodes[0].url)
            desktops.append(d)
            d.opened()
        for k in range(5):
            d = Desktop(w, f"away{k}", cl.nodes[0].url, hold_ms=300)
            d.opened()
            if node_of(pg, d.session) == "n1":
                raise Fail("with node 1 full, a desktop through it opened on node 1")
            away.append(d.summary()["first_frame_ms"])
            d = Desktop(w, f"home{k}", cl.nodes[1].url, hold_ms=300)
            d.opened()
            if node_of(pg, d.session) != "n2":
                raise Fail(f"with room on node 2, a desktop through it opened on {node_of(pg, d.session)}")
            home.append(d.summary()["first_frame_ms"])
        for d in desktops:
            d.stop()
        desktops.clear()
        out["first_frame_ms"] = {"home": sorted(home), "away": sorted(away),
                                 "home_p50": statistics.median(home), "away_p50": statistics.median(away),
                                 "away_over_home": round(statistics.median(away) / statistics.median(home), 2)}
        out["frames_min"] = min(frames)
        out["placed_on"] = {f"n{n.i}": list(out["placed"].values()).count(f"n{n.i}") for n in cl.nodes}
        del out["placed"]
        out["load"] = load_avg()
        result["capacity"] = out
        say(f"capacity: {json.dumps(out['carried'])}, first frame home {out['first_frame_ms']['home_p50']} ms, "
            f"placed elsewhere {out['first_frame_ms']['away_p50']} ms")
    finally:
        for d in desktops:
            d.stop()
        cl.stop()


# --- Sessions, runs, a waiting run and the relay (just scale) --------------------------------------

def open_sessions(pg: Postgres) -> int:
    return int(pg.sql("SELECT count(*) FROM session_nodes WHERE node <> 'seed.invalid'")[0][0])


def per_each(base: dict, now: dict, count: int) -> dict:
    """What COUNT sessions (or runs) added to the cluster, each: CPU, PSS, store calls, rows."""
    return {
        "count": count,
        "cpu_pct": round((now["total"]["cpu_pct"] - base["total"]["cpu_pct"]) / count, 3),
        "pss_mb": round((now["total"]["pss_mb"] - base["total"]["pss_mb"]) / count, 2),
        "store_calls_per_s": round((now["total"]["store_calls_per_s"] - base["total"]["store_calls_per_s"]) / count, 3),
        "pg_xacts_per_s": round((now["postgres"]["xacts_per_s"] - base["postgres"]["xacts_per_s"]) / count, 3),
        # Under the idle cluster's own reads (thousands a second, in whole scans) a few sessions'
        # rows are noise: 0 when the difference is.
        "pg_rows_read_per_s": max(0.0, round((now["postgres"]["rows_read_per_s"] - base["postgres"]["rows_read_per_s"]) / count, 1)),
        "load": now["load"],
    }


def agent_session(node, key: str) -> None:
    p = run(SALSA_DEV, "mcp", "call", "--dev", "--state-dir", str(node.state), "--insecure", "--open", "dev-ssh",
            "--open-key", key, "shell_run", json.dumps({"cmd": "true"}), check=False, timeout=120)
    if p.returncode != 0 or '"isError": true' in p.stdout or '"isError":true' in p.stdout:
        raise Fail(f"an agent's terminal ({key}) through node {node.i}: {p.stdout[-400:]} {p.stderr[-400:]}")


def sessions(cl: Cluster, args, result: dict) -> None:
    """Each class of session the box carries, added in turn, a window after each."""
    out: dict = {}
    procs: list[subprocess.Popen] = []
    desktops: list[Desktop] = []
    runs: list[Path] = []
    try:
        before = result["links"]
        # People's terminals, through the front, held.
        say(f"sessions: {args.terminals} people's terminals through the front")
        for i in range(args.terminals):
            procs.append(subprocess.Popen(
                [SALSA_DEV, "probe", "term", "--url", cl.front_url.replace("https://", "wss://") + "/swp",
                 "--insecure", "--target", "dev-ssh", "--open-then-close", "--hold-ms", "3600000", "--json"],
                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL, start_new_session=True))
        wait_for(180, f"{args.terminals} terminals open", lambda: open_sessions(cl.pg) >= args.terminals)
        time.sleep(args.settle)
        w1 = window(cl, args.window, f"{args.terminals} people's terminals")
        out["terminal"] = per_each(before, w1, args.terminals)
        # Agents' terminals, each through the node its turn names, opened and left open (leased).
        say(f"sessions: {args.agents} agents' terminals")
        with concurrent.futures.ThreadPoolExecutor(8) as pool:
            list(pool.map(lambda i: agent_session(cl.nodes[i % len(cl.nodes)], f"scale-{i}"), range(args.agents)))
        time.sleep(args.settle)
        w2 = window(cl, args.window, f"and {args.agents} agents' terminals")
        out["agent"] = per_each(w1, w2, args.agents)
        # Desktops on the simulated computers, through the front.
        say(f"sessions: {args.desktops} desktops on simulated computers")
        for i in range(args.desktops):
            d = Desktop(cl.w, f"fleet-desk{i}", cl.front_url, target=f"fleet-{i * 97 % args.clients + 1}",
                        hold_ms=3_600_000)
            desktops.append(d)
            d.opened()
        time.sleep(args.settle)
        w3 = window(cl, args.window, f"and {args.desktops} desktops")
        out["desktop"] = per_each(w2, w3, args.desktops)
        # Runs on the fake provider, each held running (its model's second answer held).
        say(f"runs: {args.runs} fake-provider runs, held running")
        go = cl.w / "go"
        for i in range(args.runs):
            node = cl.nodes[i % len(cl.nodes)]
            p = run(sys.executable, "-I", str(C.AGENT_RUN), "dev-ssh", f"scale run {i}", "--url", node.url,
                    "--hold", f"1:{go}", "--", "say", "I look.", "shell", "true", "say", "Done.", "done", timeout=120)
            f = cl.w / f"run{i}.json"
            f.write_text(p.stdout)
            runs.append(f)
        ids = {json.loads(f.read_text())["run"] for f in runs}

        def running() -> bool:
            _, doc, _ = get(cl.nodes[0].url, "/api/v1/runs?ended=false&limit=50")
            return sum(1 for r in doc.get("items", []) if r["id"] in ids and r["state"] == "running") == len(ids)
        wait_for(120, f"{args.runs} runs running", running)
        time.sleep(args.settle)
        w4 = window(cl, args.window, f"and {args.runs} runs running")
        out["run"] = per_each(w3, w4, args.runs)
        out["windows"] = [w1, w2, w3, w4]
        out["open"] = {"terminals": args.terminals, "agents": args.agents, "desktops": args.desktops,
                       "runs": args.runs, "clients": args.clients}
        # The relay, with all that open.
        say("the relay: a keystroke and an agent's observe, at home and through another node")
        p = run(SALSA_DEV, "bench", "relay", "--direct", cl.nodes[0].url, "--via", cl.nodes[1].url, "--insecure",
                "--terminal", "dev-ssh", "--desktop", "desk", "--rounds", "3", "--samples", "40",
                "--observe", "desk", "--agent-file", str(cl.nodes[0].state / "dev-agent.json"),
                "--via-agent-file", str(cl.nodes[1].state / "dev-agent.json"), "--json", timeout=600)
        out["relay"] = json.loads(p.stdout)
        say(f"  {json.dumps({k: out['relay'][k].get('added_p50_ms') for k in ('terminal', 'desktop', 'observe')})}")
        go.touch()
        for f in runs:
            run(sys.executable, "-I", str(C.AGENT_RUN), "--stop", str(f), "--rm", check=False, timeout=120)
        runs.clear()
        result["sessions"] = out
        waiting(cl, args, result)
    finally:
        for f in runs:
            run(sys.executable, "-I", str(C.AGENT_RUN), "--stop", str(f), "--rm", check=False, timeout=120)
        for d in desktops:
            d.stop()
        for p in procs:
            if p.poll() is None:
                os.killpg(p.pid, signal.SIGTERM)
        for p in procs:
            try:
                p.wait(timeout=30)
            except subprocess.TimeoutExpired:
                os.killpg(p.pid, signal.SIGKILL)


@contextlib.contextmanager
def terminals_held(cl: Cluster):
    """A person's terminal held on each node meanwhile, so that every node's access sweep runs in
    the windows as it does at the bar, whatever the measured runs hold."""
    procs = [subprocess.Popen(
        [SALSA_DEV, "probe", "term", "--url", n.url.replace("https://", "wss://") + "/swp",
         "--insecure", "--target", "dev-ssh", "--open-then-close", "--hold-ms", "3600000", "--json"],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL, start_new_session=True)
        for n in cl.nodes]
    try:
        wait_for(60, "a person's terminal open on each node", lambda: open_sessions(cl.pg) >= len(cl.nodes))
        yield
    finally:
        for p in procs:
            os.killpg(p.pid, signal.SIGTERM)
        for p in procs:
            try:
                p.wait(timeout=30)
            except subprocess.TimeoutExpired:
                os.killpg(p.pid, signal.SIGKILL)


# The instance's checks of waiting runs a second in the measure's cluster (`[limits]
# run_checks_per_s`), low enough that a crowd of a few dozen runs meets it: each node's share is a
# third of it.
CHECKS_PER_S = 6
# The runs whose checks are measured, each checking every 2 s: 1.5 checks a second, within node
# 1's share of CHECKS_PER_S, so that none waits its turn.
WAITERS = 3
# The runs of the crowd, each checking every 2 s: CROWD / 2 checks a second wanted through node 1,
# against its share of CHECKS_PER_S. Under the 16 runs a person may have going.
CROWD = 14


def waiting(cl: Cluster, args, result: dict) -> None:
    """WAITERS runs waiting for a file that never comes, each checked every 2 s: what each check
    costs, over windows of twice `--window` (a check's few transactions against Postgres's own
    swings of a transaction or two a second). Then a crowd of them: the checks a second its node
    makes, against its share."""
    say(f"{WAITERS} waiting runs: a check every 2 s each, on a session kept from one check to the next")
    node = cl.nodes[0]
    time.sleep(args.settle)
    base = window(cl, 2 * args.window, "before the waiting runs")
    files = []
    try:
        for i in range(WAITERS):
            p = run(sys.executable, "-I", str(C.AGENT_RUN), "dev-ssh", f"wait for a file {i}", "--url", node.url, "--",
                    "say", "I wait.", "wait_for", "the file", "with", "check_every", "2", "with", "command",
                    '"test -e /nonexistent-scale-measure"', "say", "Came.", "done", timeout=120)
            f = cl.w / f"waiting{i}.json"
            f.write_text(p.stdout)
            files.append(f)
        ids = {json.loads(f.read_text())["run"] for f in files}

        def checks() -> list[int]:
            _, doc, _ = get(node.url, "/api/v1/runs?ended=false&limit=50")
            return [((r.get("wait") or {}).get("checks") or 0) for r in doc.get("items", []) if r["id"] in ids]
        wait_for(60, "the runs asleep, checking", lambda: len(checks()) == WAITERS and min(checks()) >= 1)
        c0, t0 = sum(checks()), time.monotonic()
        w = window(cl, 2 * args.window, f"{WAITERS} runs waiting, a check every 2 s each")
        made = sum(checks()) - c0
        # Their checks over the whole time since (the window and its stats' settle).
        per_s = made / (time.monotonic() - t0)
        if made < 5 * WAITERS:
            raise Fail(f"the waiting runs checked {made} times in {w['seconds']} s")
        each = {
            "runs": WAITERS, "checks": made, "seconds": round(time.monotonic() - t0, 1),
            "ms_apart": round(1000 * WAITERS / per_s),
            "cpu_pct_s": round((w["total"]["cpu_pct"] - base["total"]["cpu_pct"]) / 100 / per_s, 4),
            "store_calls": round((w["total"]["store_calls_per_s"] - base["total"]["store_calls_per_s"]) / per_s, 1),
            "pg_xacts": round((w["postgres"]["xacts_per_s"] - base["postgres"]["xacts_per_s"]) / per_s, 1),
            "pg_rows": round((w["postgres"]["rows_read_per_s"] - base["postgres"]["rows_read_per_s"]) / per_s, 1),
            "load": w["load"],
        }
        result["waiting"] = each
        say(f"  each check: {json.dumps(each)}")
    finally:
        for f in files:
            run(sys.executable, "-I", str(C.AGENT_RUN), "--stop", str(f), "--rm", check=False, timeout=120)
    crowd(cl, args, result)


def crowd(cl: Cluster, args, result: dict) -> None:
    """CROWD runs through node 1 waiting with a check every 2 s, more than its share of the
    instance's checks a second: the checks it makes a second hold to the share, and a check that
    waited its turn says so on its run."""
    node, share = cl.nodes[0], CHECKS_PER_S / len(cl.nodes)
    say(f"a crowd: {CROWD} runs waiting through node 1, {CROWD / 2:g} checks a second wanted, its share {share:g}")
    time.sleep(args.settle)
    base = window(cl, args.window, "before the crowd")
    files = []
    try:
        for i in range(CROWD):
            p = run(sys.executable, "-I", str(C.AGENT_RUN), "dev-ssh", f"wait in a crowd {i}", "--url", node.url, "--",
                    "say", "I wait.", "wait_for", "the file", "with", "check_every", "2", "with", "command",
                    '"test -e /nonexistent-scale-measure"', "say", "Came.", "done", timeout=120)
            f = cl.w / f"crowd{i}.json"
            f.write_text(p.stdout)
            files.append(f)
        ids = {json.loads(f.read_text())["run"] for f in files}

        def waits() -> list:
            # Through the node that drives them: their checks as they are (another node's are as of
            # the run's last write).
            out, cursor = [], ""
            while True:
                _, doc, _ = get(node.url, f"/api/v1/runs?ended=false&limit=50{cursor}")
                out += [r["wait"] for r in doc.get("items", []) if r["id"] in ids and r["state"] == "sleeping" and r["wait"]]
                if not doc.get("next_cursor"):
                    return out
                cursor = f"&cursor={doc['next_cursor']}"
        wait_for(120, f"{CROWD} runs asleep, checking", lambda: sum(1 for w in waits() if w["checks"] >= 1) == CROWD)
        time.sleep(args.settle)
        c0, t0 = sum(w["checks"] for w in waits()), time.monotonic()
        w = window(cl, args.window, f"{CROWD} runs waiting through node 1")
        after = waits()
        made, seconds = sum(x["checks"] for x in after) - c0, time.monotonic() - t0
        late = [x["turn_waited_s"] for x in after if x.get("turn_waited_s")]
        out = {
            "runs": CROWD, "wanted_per_s": CROWD / 2, "checks_per_s_limit": CHECKS_PER_S, "share_per_s": round(share, 2),
            "checks": made, "seconds": round(seconds, 1), "checks_per_s": round(made / seconds, 2),
            "pg_xacts_per_s": round(w["postgres"]["xacts_per_s"] - base["postgres"]["xacts_per_s"], 1),
            "waited_turn": len(late), "turn_waited_s_most": max(late, default=0), "load": w["load"],
        }
        result["crowd"] = out
        say(f"  the crowd: {json.dumps(out)}")
        if out["checks_per_s"] > share * 1.1:
            raise Fail(f"node 1 made {out['checks_per_s']} checks a second, over its share of {share:g}")
        if not late:
            raise Fail(f"no run of the crowd said its check waited its turn: {after[:3]}")
    finally:
        for f in files:
            run(sys.executable, "-I", str(C.AGENT_RUN), "--stop", str(f), "--rm", check=False, timeout=120)


# What an agent run's turn costs the store: TURN_RUNS runs, each on a simulated computer's desktop
# of its own, looking at it every TURN_PACE s, as the lab's runs did (their turns cost the store 164
# queries and 48 transactions there). LOOKS turns each, more than the measure sees.
TURN_RUNS = 16
TURN_PACE = 20
LOOKS = 40


def statements(pg: Postgres) -> dict[str, int]:
    """Each statement's calls so far (`pg_stat_statements`: its BEGINs, SAVEPOINTs and COMMITs
    too), by its text, the measure's own reads aside."""
    rows = pg.sql("SELECT regexp_replace(query, '\\s+', ' ', 'g'), sum(calls) FROM pg_stat_statements "
                  "WHERE dbid = (SELECT oid FROM pg_database WHERE datname = current_database()) "
                  "AND query NOT LIKE '%pg\\_stat%' GROUP BY 1")
    return {q: int(n) for q, n in rows}


def target_reads(pg: Postgres) -> int:
    """The times Postgres has read the targets' table: its scans, by index or whole."""
    return int(pg.sql("SELECT seq_scan + coalesce(idx_scan, 0) FROM pg_stat_user_tables WHERE relname = 'targets'")[0][0])


def turns_of(logs: list[Path]) -> int:
    """The model's answers asked for so far, the runs' turns: a line of each vendor's log each."""
    return sum(len(f.read_text().splitlines()) for f in logs if f.exists())


def store_reads(pg: Postgres, logs: list[Path], seconds: float) -> dict:
    """What the store did over SECONDS (and the settle of its stats after): each statement's calls,
    the transactions and the targets' reads, and the runs' turns meanwhile."""
    t0, s0, x0, r0, n0 = time.monotonic(), statements(pg), pg.counters()["xacts"], target_reads(pg), turns_of(logs)
    time.sleep(seconds + STATS_SETTLE)
    t1, s1, x1, r1, n1 = time.monotonic(), statements(pg), pg.counters()["xacts"], target_reads(pg), turns_of(logs)
    return {"seconds": t1 - t0, "turns": n1 - n0, "xacts": x1 - x0 - 2, "target_reads": r1 - r0,
            "calls": {q: n - s0.get(q, 0) for q, n in s1.items() if n - s0.get(q, 0) > 0}}


def turns(cl: Cluster, args, result: dict) -> None:
    """TURN_RUNS runs looking at their desktops: what a turn costs the store, by Postgres's own
    count of its statements, less what the cluster makes without them over as long, a person's
    terminal held on each node in both (each node's access sweep is the node's, not a turn's)."""
    cl.pg.sql("CREATE EXTENSION IF NOT EXISTS pg_stat_statements")
    fleet, _ = link_fleet(cl, TURN_RUNS)
    files: list[Path] = []
    try:
        time.sleep(args.settle)
        say(f"the store without runs, {2 * args.window:g} s")
        base = store_reads(cl.pg, [], 2 * args.window)
        steps: list[str] = []
        for i in range(LOOKS):
            steps += ["say", f"I look ({i + 1}).", "screenshot"]
        steps += ["say", "Seen enough.", "done"]
        say(f"{TURN_RUNS} runs, each looking at its desktop every {TURN_PACE} s")
        for i in range(TURN_RUNS):
            node = cl.nodes[i % len(cl.nodes)]
            p = run(sys.executable, "-I", str(C.AGENT_RUN), f"fleet-{i + 1}", f"look {i}", "--url", node.url,
                    "--pace", str(TURN_PACE), "--", *steps, timeout=120)
            f = cl.w / f"turns{i}.json"
            f.write_text(p.stdout)
            files.append(f)
        logs = [Path(json.loads(f.read_text())["log"]) for f in files]
        # Past its first turn, which opens its desktop.
        wait_for(4 * TURN_PACE + 60, f"{TURN_RUNS} runs past their first turn",
                 lambda: all(f.exists() and len(f.read_text().splitlines()) >= 2 for f in logs))
        say(f"the store with them, {2 * args.window:g} s")
        w = store_reads(cl.pg, logs, 2 * args.window)
        if w["turns"] < TURN_RUNS:
            raise Fail(f"the runs took {w['turns']} turns in {w['seconds']:.0f} s")
        ids = {json.loads(f.read_text())["run"] for f in files}
        _, doc, _ = get(cl.nodes[0].url, "/api/v1/runs?ended=false&limit=50")
        going = {r["id"] for r in doc.get("items", []) if r["state"] == "running"}
        if ids - going:
            raise Fail(f"runs not running at the window's end: {sorted(ids - going)}")
        rate = w["seconds"] / base["seconds"]

        def each(n: float) -> float:
            return round(max(0.0, n) / w["turns"], 2)
        by = {q: n - base["calls"].get(q, 0) * rate for q, n in w["calls"].items()}
        top = sorted(by.items(), key=lambda kv: -kv[1])
        out = {
            "runs": TURN_RUNS, "pace_s": TURN_PACE, "turns": w["turns"], "seconds": round(w["seconds"], 1),
            "queries": each(sum(by.values())),
            "xacts": each(w["xacts"] - base["xacts"] * rate),
            "target_reads": each(w["target_reads"] - base["target_reads"] * rate),
            "statements": [{"calls": each(n), "query": q[:200]} for q, n in top if n / w["turns"] >= 0.05],
            "load": load_avg(),
        }
        result["turn"] = out
        say(f"  a turn: {out['queries']} queries, {out['xacts']} transactions, {out['target_reads']} reads of "
            f"the targets' table; {json.dumps(out['statements'][:12], indent=1)}")
    finally:
        for f in files:
            run(sys.executable, "-I", str(C.AGENT_RUN), "--stop", str(f), "--rm", check=False, timeout=120)
        fleet.stop()


# --- The report ------------------------------------------------------------------------------------

def floor0(v: float) -> float:
    """A cost under the window's noise, which can come out below none: none."""
    return max(0.0, v)


def span(load: list) -> str:
    return f"{load[0]}–{load[1]}"


def table(rows: list[list], head: list[str]) -> str:
    lines = ["| " + " | ".join(head) + " |", "|" + "---|" * len(head)]
    lines += ["| " + " | ".join(str(c) for c in r) + " |" for r in rows]
    return "\n".join(lines)


def markdown(r: dict) -> str:
    """The report's measured part: its tables, from the run's JSON."""
    out = [BEGIN, "", f"Measured by `just scale` on {r['date']} (commit {r['commit']}), the load beside each "
           "number. `docs/reports/scale.json` has all of it.", ""]
    if "empty" in r:
        out += ["### Nobody using it", ""]
        rows = []
        for key, label in (("empty", "empty"), ("seeded", "the bar's instance"), ("links", f"and {r['fleet']['clients']:,} idle links")):
            w = r[key]
            rows.append([label, w["total"]["cpu_pct"], w["total"]["pss_mb"], w["total"]["store_calls_per_s"],
                         w["postgres"]["xacts_per_s"], w["postgres"]["rows_read_per_s"], w["postgres"]["cpu_pct"],
                         span(w["load"])])
        out += [table(rows, ["The instance", "3 nodes' CPU (% of one)", "their memory (MB)", "store calls/s",
                             "Postgres transactions/s", "rows read/s", "Postgres CPU (%)", "load"]), ""]
        for key in ("empty", "seeded", "links"):
            nodes = r[key]["nodes"]
            out.append(f"- {r[key]['what']}: " + "; ".join(
                f"{n} {v['cpu_pct']}% CPU, {v['pss_mb']} MB ("
                + ", ".join(f"{p} {m}" for p, m in (v.get("pss_mb_by_process") or {}).items()) + f"), "
                f"{v['store_calls_per_s']} calls/s" for n, v in nodes.items())
                + f"; Postgres's busiest tables (rows/s) {json.dumps(r[key]['postgres']['busiest'])}")
        g, l = r["growth"], r["link"]
        out += ["", "Memory is each process's PSS, or its RSS when it isn't dumpable (a sandboxed one's "
                "smaps are its own): the keys process, the adapters, `salsa frame` and `salsa encode` count the "
                "pages they share in whole.",
                "", f"Seeded against empty: {g['store_calls_per_s']:+} store calls/s ({g['store_calls_ratio']}×), "
                f"{g['cpu_pct']:+}% CPU, {g['pss_mb']:+} MB, {g['pg_rows_read_per_s']:+} rows read/s. "
                f"Seeding took {r['seed']['seconds']} s, the nodes' start on it {r['restart_s']} s.",
                f"An idle link: {l['kb']} kB, {l['cpu_pct_per_1000']}% of one CPU for 1,000, "
                f"{l['store_calls_per_s_per_1000']} store calls/s for 1,000 "
                f"({r['fleet']['clients']:,} linked in {r['fleet']['linked_s']} s, {json.dumps(r['fleet']['spread'])}).", ""]
    if "pages" in r:
        p = r["pages"]
        out += ["### Each list's first page at the bar", ""]
        rows = [[v["what"], f"`{v['path']}`", v["items"], v["p50_ms"], v["p95_ms"], v["rows_per_request"],
                 ", ".join(f"{t} {n}" for t, n in list(v["tables"].items())[:4]), v["load"]]
                for v in p["lists"].values()]
        out += [table(rows, ["List", "Request", "Items", "p50 (ms)", "p95 (ms)", "Rows read", "of which", "load"]),
                "", f"Through node 1, {next(iter(p['lists'].values()))['requests']} requests each. The rows are "
                f"Postgres's (`pg_stat_user_tables` and `_indexes`: a sequential scan's rows and an index scan's "
                f"entries) over the requests, by table, less what the idle cluster reads meanwhile "
                f"({p['background_rows_per_s']} a second, {json.dumps(p['background'])}): good to a few tens, "
                f"and a table under 5 a request isn't named.", ""]
    if "capacity" in r:
        c = r["capacity"]
        out += ["### Capacity by nodes", "",
                table([[i + 1, v] for i, v in enumerate(c["carried"].values())], ["Nodes", f"Desktops carried ({c['desktops_a_node']} a node), the next refused `at_capacity`"]),
                "", f"Placed: {json.dumps(c['placed_on'])}; every one had frames (at least {c['frames_min']}). "
                f"Then, node 1 full, in turn: a desktop opened through node 1, which places it on another node and "
                f"relays it, first frame {c['first_frame_ms']['away']} ms; and one opened through node 2, at home "
                f"there, {c['first_frame_ms']['home']} ms (load {c['load']}).", ""]
    if "sessions" in r:
        s = r["sessions"]
        out += ["### What each session and run costs", "",
                f"Added in turn to the seeded cluster with its {s['open']['clients']:,} links, a window after each:", ""]
        rows = [[label, s[k]["count"], floor0(s[k]["cpu_pct"]), s[k]["pss_mb"], floor0(s[k]["store_calls_per_s"]),
                 floor0(s[k]["pg_xacts_per_s"]), floor0(s[k]["pg_rows_read_per_s"]), span(s[k]["load"])]
                for k, label in (("terminal", "a person's terminal"), ("agent", "an agent's terminal"),
                                 ("desktop", "a desktop (a simulated computer's)"), ("run", "a run, running"))]
        out += [table(rows, ["Each", "open", "CPU (% of one)", "memory (MB)", "store calls/s", "Postgres transactions/s",
                             "rows read/s", "load"]), "",
                "Each is what the class added to the window before it, over the sessions added: idle sessions, held "
                "open (a run held at its model's second answer, its terminal open). A 0 is under the window's noise "
                "(the idle cluster's own reads come in whole scans of thousands of rows). Memory is RSS for the "
                "sandboxed processes (the adapter, `salsa frame`, `salsa encode`, the runner), which counts what "
                "they share: the density bench in `docs/reports/m2-density.json` reads a terminal's PSS as 4.0 MB.", ""]
        rl = s["relay"]
        out += ["### The relay", "", table([[k, rl[k]["direct_ms"]["p50"], rl[k]["relayed_ms"]["p50"], rl[k]["added_p50_ms"]]
                                            for k in ("terminal", "desktop", "observe")],
                                           ["", "at home, p50 (ms)", "through another node, p50 (ms)", "added (ms)"]),
                "", f"`salsa-dev bench relay`, with all of the above open (load {span(rl.get('load') or ['?', '?'])}): "
                "a keystroke's echo in a terminal and a desktop, and an agent's `observe` of a desktop (its whole "
                "answer, the screen's PNG in it), at the node that holds the session and through another.", ""]
    if "waiting" in r:
        wt = r["waiting"]
        out += ["### A waiting run", ""]
        if "date" in wt:
            out += [f"Measured by `just scale waiting` on {wt['date']} (commit {wt['commit']}).", ""]
        runs = wt.get("runs", 1)
        out += [(f"A run waiting with `check_every` 2 made {wt['checks']} checks in {wt['seconds']} s, one every "
                 if runs == 1 else
                 f"{runs} runs waiting with `check_every` 2 made {wt['checks']} checks in {wt['seconds']} s, each one every ")
                + f"{wt['ms_apart']} ms. Each check (its command, on the session kept from the check before) "
                f"cost {wt['store_calls']} store calls, {wt['pg_xacts']} Postgres transactions and {wt['pg_rows']} "
                f"rows read; its CPU, "
                + (f"{wt['cpu_pct_s']} CPU-seconds" if wt["cpu_pct_s"] > 0 else "under the window's noise")
                + f" (load {span(wt['load'])}).", ""]
    if "crowd" in r:
        c = r["crowd"]
        out += [f"{c['runs']} runs waiting through node 1, each checking every 2 s ({c['wanted_per_s']:g} checks a second "
                f"wanted), with `[limits] run_checks_per_s = {c['checks_per_s_limit']}` (node 1's share "
                f"{c['share_per_s']:g} a second, the three nodes up): node 1 made {c['checks_per_s']} checks a second "
                f"({c['checks']} in {c['seconds']} s), {c['pg_xacts_per_s']} Postgres transactions a second more than "
                f"before them; {c['waited_turn']} of the runs said their last check waited its turn, up to "
                f"{c['turn_waited_s_most']} s (load {span(c['load'])}).", ""]
    if "turn" in r:
        t = r["turn"]
        out += ["### A running run's turn", ""]
        if "date" in t:
            out += [f"Measured by `just scale turns` on {t['date']} (commit {t['commit']}).", ""]
        a_second = 1 / t["pace_s"]
        out += [f"{t['runs']} runs, each looking at its computer's desktop every {t['pace_s']} s, took {t['turns']} "
                f"turns in {t['seconds']} s. A turn (the model's answer, its screenshot's call and the request for "
                f"the next) cost the store **{t['queries']} statements** in {t['xacts']} transactions, and "
                f"{t['target_reads']} reads of the targets' table: a run at a look every {t['pace_s']} s "
                f"{round(t['queries'] * a_second, 2)} statements and {round(t['xacts'] * a_second, 2)} transactions "
                f"a second (Postgres's `pg_stat_statements` over two minutes, less the cluster's own without them; "
                f"load {t['load']} at the window's end). Its statements, a turn:", "",
                table([[s["calls"], f"`{s['query'][:120]}`"] for s in t["statements"]], ["A turn", "Statement"]), ""]
    out.append(END)
    return "\n".join(out)


def write_report(r: dict) -> None:
    REPORT_JSON.write_text(json.dumps(r, indent=1) + "\n")
    text = REPORT_MD.read_text()
    part = markdown(r)
    if BEGIN in text and END in text:
        text = text[:text.index(BEGIN)] + part + text[text.index(END) + len(END):]
    else:
        text = text.rstrip("\n") + "\n\n" + part + "\n"
    REPORT_MD.write_text(text)
    say(f"wrote {REPORT_JSON} and {REPORT_MD}")


# --- Main ------------------------------------------------------------------------------------------

def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("part", choices=["idle", "pages", "capacity", "waiting", "turns", "bar", "report"],
                    help="report: write scale.md's measured part again from docs/reports/scale.json")
    ap.add_argument("--clients", type=int, default=4000, help="simulated computers linked (idle, bar)")
    ap.add_argument("--window", type=float, default=60, help="each window's seconds")
    ap.add_argument("--settle", type=float, default=15, help="seconds before each window")
    ap.add_argument("--requests", type=int, default=200, help="requests of each list's first page")
    ap.add_argument("--terminals", type=int, default=100)
    ap.add_argument("--agents", type=int, default=100)
    ap.add_argument("--desktops", type=int, default=8)
    ap.add_argument("--runs", type=int, default=12)
    ap.add_argument("--write", action="store_true", help="write docs/reports/scale.json and scale.md's part")
    ap.add_argument("--keep", type=Path, help="leave the nodes' logs here")
    args = ap.parse_args()
    if args.part == "report":
        write_report(json.loads(REPORT_JSON.read_text()))
        return 0
    # Thousands of links through the front, a socket each way.
    soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
    resource.setrlimit(resource.RLIMIT_NOFILE, (hard, hard))
    w = Path(tempfile.mkdtemp(prefix="scale-bar-", dir=os.environ.get("GATE_TMP")))
    result: dict = {"part": args.part, "date": time.strftime("%Y-%m-%d"),
                    "commit": run("git", "-C", str(ROOT), "rev-parse", "--short", "HEAD", check=False).stdout.strip(),
                    "machine": {"cpus": os.cpu_count(), "load_at_start": load_avg()}}
    pg = cl = fleet = None
    status = 1
    try:
        pg = Postgres(w / "pg")
        if args.part == "capacity":
            capacity(w / "capacity", pg, args, result)
        else:
            # An agent's sessions: the bar's agents' terminals are the dev agent's.
            cl = Cluster(w, pg, f"\n[limits]\nsessions = 1000\nrun_checks_per_s = {CHECKS_PER_S}\n")
            cl.up()
            if args.part in ("idle", "bar"):
                fleet = idle(cl, args, result)
            elif args.part == "turns":
                with terminals_held(cl):
                    turns(cl, args, result)
            else:
                result["seed"] = seed(cl)
                cl.restart()
                time.sleep(args.settle)
            if args.part in ("pages", "bar"):
                pages(cl, args, result)
            if args.part == "waiting":
                with terminals_held(cl):
                    waiting(cl, args, result)
            if args.part == "bar":
                sessions(cl, args, result)
                fleet.stop()
                fleet = None
                cl.stop()
                cl = None
                pg.stop()
                pg = Postgres(w / "pg2")
                capacity(w / "capacity", pg, args, result)
        result["machine"]["load_at_end"] = load_avg()
        print(json.dumps(result))
        if args.write and args.part in ("waiting", "turns"):
            # Its part of the report, the rest as `just scale` measured it.
            kept = json.loads(REPORT_JSON.read_text())
            for key in ("waiting", "crowd") if args.part == "waiting" else ("turn",):
                kept[key] = {**result[key], "date": result["date"], "commit": result["commit"]}
            write_report(kept)
        elif args.write:
            write_report(result)
        status = 0
    except Fail as e:
        print(f"FAIL: {e}")
        if cl:
            for n in cl.nodes:
                print(f"--- node {n.i}:\n{n.tail()}")
    finally:
        if fleet:
            fleet.stop()
        if cl:
            cl.stop()
        if args.keep:
            args.keep.mkdir(parents=True, exist_ok=True)
            for log in w.rglob("node*.log"):
                shutil.copy(log, args.keep / f"{log.parent.name}-{log.name}")
        if pg:
            pg.stop()
        if status == 0:
            shutil.rmtree(w, ignore_errors=True)
    return status


if __name__ == "__main__":
    sys.exit(main())
