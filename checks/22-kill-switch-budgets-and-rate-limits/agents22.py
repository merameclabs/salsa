#!/usr/bin/env python3
"""Gate 22's scripted client (and its bench), on gate 21's mcp21.py and gate 19's oauth.py, which it
loads by path. Run with `python3 -I`. It speaks to a `salsa serve` at --base, trusting --ca, and
prints one JSON object per run, for jq.

    agents22.py --base URL --ca FILE SUBCOMMAND …

    apps            app_list: GET /api/v1/me/apps                     {"status", "ms", "type", "body"}
    tokens          connector_token_list: GET /api/v1/me/connector-tokens
                                                                       {"status", "ms", "type", "body"}
    kills           admin_kill_list: GET /api/v1/admin/kills          {"status", "ms", "type", "body"}
    kill ID         agent_kill: POST /api/v1/me/agents/{ID}/kill, ID percent-encoded, with no body
                    or --raw TEXT                                      {"status", "ms", "type", "body"}
    lift ID         agent_lift: POST /api/v1/me/agents/{ID}/lift, likewise
                                                                       {"status", "ms", "type", "body"}
                    The page's calls carry --cookie's session ("" for none, as in --dev) and
                    `Sec-Fetch-Site: --site` (same-origin by default). "type" is the answer's
                    Content-Type; "body" its JSON, or its text ("" for a 204).
    many DIR        the page's calls above, read from stdin one a line: NAME, then the call's
                    arguments, separated by the character 0x1f. Each is sent in turn, on a
                    connection of its own as when it is run alone, and its JSON written to
                    DIR/NAME.json (one Python start for many calls: a start costs more than a call)
    burst N TOOL ARGUMENTS
                    N tools/call of TOOL with ARGUMENTS (JSON) one after another on one kept-alive
                    connection, as --token or --agent-file: each answer's tool error code, or "ok"
                    {"codes": [...], "refused": the first refusal's {"sc", "text"} or null}
    together N TOOL ARGUMENTS
                    N tools/call at once, one thread each; "{i}" in ARGUMENTS becomes the call's
                    number (0…N-1)                                     {"codes": [...], "answers": [...]}
    bench-kill      the kill bench: --count trials, each killed through the
                    page (--via page: agent_kill as --cookie's user) or `salsa agent kill` (--via
                    cli, with --salsa and --state-dir), then lifted the same way (agent_lift, or
                    `salsa agent lift`)
                    {"kill_ms": {"p50", "p95", "p99", "max", "n"}} or {"kill_cli_ms": {…}}

A job's processes are the ones whose environment holds SALSA_JOB=JOB (the test sshd runs as this
user, in this pid namespace). A zombie counts as gone.
"""

import argparse
import http.client
import importlib.util
import json
import os
import pathlib
import statistics
import subprocess
import sys
import threading
import time
import urllib.parse

_MCP21 = pathlib.Path(__file__).resolve().parents[1] / "21-per-action-policy-and-confirm" / "mcp21.py"
_spec = importlib.util.spec_from_file_location("mcp21", _MCP21)
assert _spec is not None and _spec.loader is not None, f"can't load {_MCP21}"
mcp21 = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(mcp21)
oauth = mcp21.oauth

LISTS = {"apps": "/api/v1/me/apps", "tokens": "/api/v1/me/connector-tokens", "kills": "/api/v1/admin/kills"}


def agent_path(agent, op):
    """agent_kill's or agent_lift's path: the agent's id percent-encoded as one segment (a
    connector token's ct-…/for:u-… has a /)."""
    return f"/api/v1/me/agents/{urllib.parse.quote(agent, safe=':')}/{op}"


def page(srv, method, path, cookie, site, body=None):
    h = oauth.site(cookie, post=method == "POST")
    if site != "same-origin":
        h["Sec-Fetch-Site"] = site
    t0 = time.perf_counter()
    r = srv.send(method, path, h, body)
    return {"status": r["status"], "ms": round((time.perf_counter() - t0) * 1000, 3),
            "type": r["headers"].get("content-type"), "body": r["body"]}


def code_of(r):
    if r["status"] != 200 or r["result_type"] != "complete":
        return f"http-{r['status']}-{r['result_type']}"
    if r["is_error"]:
        return (r["sc"] or {}).get("code", "error")
    return "ok"


def burst(srv, a):
    c = mcp21.Caller(srv, a)
    args = json.loads(a.arguments)
    codes, refused = [], None
    for _ in range(a.n):
        r = c.call(a.tool, args, keep=True)
        codes.append(code_of(r))
        if refused is None and codes[-1] != "ok":
            refused = {"sc": r["sc"], "text": r["text"]}
    return {"codes": codes, "refused": refused}


def together(a):
    answers = [None] * a.n

    def one(i):
        srv = oauth.Server(a.base, a.ca)
        r = mcp21.Caller(srv, a).call(a.tool, json.loads(a.arguments.replace("{i}", str(i))))
        answers[i] = {"code": code_of(r), "sc": r["sc"]}

    threads = [threading.Thread(target=one, args=(i,)) for i in range(a.n)]
    for t in threads:
        t.start()
    for t in threads:
        t.join(120)
    return {"codes": [x["code"] if x else "no-answer" for x in answers], "answers": answers}


def job_pids(job):
    want = b"SALSA_JOB=" + job.encode()
    pids = []
    for p in os.listdir("/proc"):
        if not p.isdigit():
            continue
        try:
            with open(f"/proc/{p}/environ", "rb") as f:
                if want in f.read().split(b"\0"):
                    pids.append(int(p))
        except OSError:
            pass
    return pids


def live(pid):
    try:
        with open(f"/proc/{pid}/stat", "rb") as f:
            state = f.read().rsplit(b")", 1)[1].split()[0]
        return state != b"Z"
    except (OSError, IndexError):
        return False


def summary(samples):
    s = sorted(samples)

    def pct(q):
        return round(s[max(0, int(len(s) * q + 0.5) - 1)], 3)

    return {"p50": round(statistics.median(s), 3), "p95": pct(0.95), "p99": pct(0.99),
            "max": round(s[-1], 3), "n": len(s)}


def must(r, what, ok):
    if not ok:
        sys.exit(f"agents22.py bench-kill: {what}: {json.dumps(r)[:600]}")
    return r


def bench_kill(srv, a):
    c = mcp21.Caller(srv, a)
    times = []
    for i in range(a.count):
        jobs = []
        for target, close in (("dev-ssh", False), ("lab-ssh", True)):
            o = must(c.call("session_open", {"target": target, "open_key": f"bench-{a.via}-{i}-{target}"}, keep=True),
                     f"session_open on {target}", lambda r: code_of(r) == "ok")
            h = o["sc"]["handle"]
            r = must(c.call("shell_run", {"handle": h, "cmd": f"sleep 600 # {a.via} {i}", "yield_ms": 0}, keep=True),
                     f"shell_run on {target}", lambda r: code_of(r) == "ok" and r["sc"]["status"] == "running")
            jobs.append(r["sc"]["job"])
            if close:
                must(c.call("session_close", {"handle": h}, keep=True), "session_close", lambda r: code_of(r) == "ok")
        pids = {}
        deadline = time.monotonic() + 10
        while len(pids) < len(jobs):
            for j in jobs:
                found = [p for p in job_pids(j) if live(p)]
                if found:
                    pids[j] = found
            if time.monotonic() > deadline:
                sys.exit(f"agents22.py bench-kill: trial {i}: the jobs never ran: {jobs}")
            time.sleep(0.01)
        all_pids = [p for ps in pids.values() for p in ps]
        t0 = time.perf_counter()
        if a.via == "page":
            k = page(srv, "POST", agent_path(a.agent, "kill"), a.cookie, "same-origin")
            must(k, f"trial {i}: the page's kill", k["status"] == 200)
        else:
            out = subprocess.run([a.salsa, "agent", "kill", a.agent, "--state-dir", a.state_dir],
                                 capture_output=True, text=True, timeout=30)
            must({"rc": out.returncode, "out": out.stdout, "err": out.stderr}, f"trial {i}: salsa agent kill",
                 out.returncode == 0 and out.stdout.startswith(f"killed {a.agent}: "))
        answered = time.perf_counter()
        while any(live(p) for p in all_pids):
            if time.perf_counter() - t0 > 10:
                sys.exit(f"agents22.py bench-kill: trial {i}: processes {all_pids} still live 10 s after the kill")
            time.sleep(0.005)
        gone = time.perf_counter()
        times.append((max(answered, gone) - t0) * 1000)
        late = [j for j in jobs if any(live(p) for p in job_pids(j))]
        if late:
            sys.exit(f"agents22.py bench-kill: trial {i}: jobs {late} have new live processes")
        r = c.call("session_open", {"target": "dev-ssh", "open_key": f"bench-{a.via}-{i}-after"}, keep=True)
        must(r, f"trial {i}: the call after the kill", code_of(r) == "agent_killed")
        if a.via == "page":
            lift = page(srv, "POST", agent_path(a.agent, "lift"), a.cookie, "same-origin")
            must(lift, f"trial {i}: the page's lift", lift["status"] == 204)
        else:
            out = subprocess.run([a.salsa, "agent", "lift", a.agent, "--state-dir", a.state_dir],
                                 capture_output=True, text=True, timeout=30)
            must({"rc": out.returncode, "out": out.stdout, "err": out.stderr}, f"trial {i}: salsa agent lift",
                 out.returncode == 0 and out.stdout.strip() == f"lifted {a.agent}")
    return {("kill_ms" if a.via == "page" else "kill_cli_ms"): summary(times)}


PAGE = ("apps", "tokens", "kills", "kill", "lift")


def parser():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--base", required=True)
    p.add_argument("--ca", required=True)
    sub = p.add_subparsers(dest="cmd", required=True)

    def who(q):
        q.add_argument("--token")
        q.add_argument("--scheme", default="Bearer")
        q.add_argument("--agent-file")
        q.add_argument("--header", action="append")
        q.add_argument("--elicit", default="none", choices=sorted(mcp21.CAPS))
        q.add_argument("--client", default="salsa-gate-22")

    def on_page(q):
        q.add_argument("--cookie", default="")
        q.add_argument("--site", default="same-origin")

    for name in LISTS:
        q = sub.add_parser(name)
        on_page(q)
    for name in ("kill", "lift"):
        q = sub.add_parser(name)
        on_page(q)
        q.add_argument("--raw")
        q.add_argument("id")
    for name in ("burst", "together"):
        q = sub.add_parser(name)
        who(q)
        q.add_argument("n", type=int)
        q.add_argument("tool")
        q.add_argument("arguments")
    q = sub.add_parser("bench-kill")
    who(q)
    q.add_argument("--cookie", default="")
    q.add_argument("--agent", required=True)
    q.add_argument("--via", choices=("page", "cli"), required=True)
    q.add_argument("--count", type=int, default=100)
    q.add_argument("--salsa")
    q.add_argument("--state-dir")
    q = sub.add_parser("many")
    q.add_argument("dir")
    return p


def on_page(srv, a):
    if a.cmd in LISTS:
        return page(srv, "GET", LISTS[a.cmd], a.cookie, a.site)
    return page(srv, "POST", agent_path(a.id, a.cmd), a.cookie, a.site, a.raw)


def many(p, srv, a):
    """The page's calls on stdin, in order: each answer in DIR/NAME.json. Stops at the first
    that can't be made, naming it, as aj does for one."""
    n = 0
    for line in sys.stdin.read().splitlines():
        name, *argv = line.split("\x1f")
        if not name or "/" in name or not argv or argv[0] not in PAGE:
            sys.exit(f"agents22.py many: line {n + 1} isn't NAME and one of {', '.join(PAGE)}: {line[:300]!r}")
        b = p.parse_args(["--base", a.base, "--ca", a.ca] + mcp21.cookie_args(argv))
        try:
            out = on_page(srv, b)
        except (OSError, http.client.HTTPException) as e:
            sys.exit(f"agents22.py many: {name} ({' '.join(argv)[:300]}): {e!r}")
        with open(os.path.join(a.dir, f"{name}.json"), "w", encoding="utf-8") as f:
            f.write(json.dumps(out, ensure_ascii=False) + "\n")
        n += 1
    if n == 0:
        sys.exit("agents22.py many: no calls on stdin")


def main():
    p = parser()
    a = p.parse_args(mcp21.cookie_args(sys.argv[1:]))

    srv = oauth.Server(a.base, a.ca)
    if a.cmd == "many":
        many(p, srv, a)
        return
    if a.cmd in PAGE:
        out = on_page(srv, a)
    elif a.cmd == "burst":
        out = burst(srv, a)
    elif a.cmd == "together":
        out = together(a)
    else:
        if a.via == "cli" and not (a.salsa and a.state_dir):
            sys.exit("agents22.py bench-kill --via cli needs --salsa and --state-dir")
        out = bench_kill(srv, a)
    print(json.dumps(out, ensure_ascii=False))


if __name__ == "__main__":
    main()
