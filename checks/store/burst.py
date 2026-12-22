#!/usr/bin/env python3
"""Agents against a store whose disk is slow. Run with
`python3 -I` by burst.sh, against the `salsa serve --dev` whose state directory is --state, started
under slow_sync.c. On gate 30's desk.py (and through it gate 21's mcp21.py), loaded by path.

    burst.py --state DIR stall  --targets T,... --edge PID [--ms 6000] [--every 3]
    burst.py --state DIR agents --targets T,... [--opens 200] [--rate 67] [--seconds 60]

Every call is made as a client makes it that starts a process for each: a token request, then the
call with that token and a proof (`salsa-dev agent token`, then `agent headers --token`). So a call
writes to the replay set three times (the assertion, the token request's proof, the call's proof)
and to the audit. A call ends one of three ways:

- answered: its result;
- told to retry: 503 `temporarily_unavailable` from the token request, 503 `store_away` (retryable)
  from the call, or a tool's error result with that code. It is made again, a new token and all,
  after RETRY s, until it is answered;
- failed: anything else (`internal`, `server_error`, an answer that says nothing of retrying, or no
  answer within GIVE_UP s of its first try). The scenario fails on the first, naming it.

stall: one agent, one session. PID is the server's edge, which slow_sync.c makes stall its next
  sync for --ms when it gets SIGUSR2. Then an observe at once (whose own writes meet the stall)
  and one --every s after the last until the stall is over, then one more. Every one of them is
  answered or told to retry and then answered, and one at least waited for the stall; prints how
  long each took.

agents: --opens agents each send a session_open in the same second (the targets taken in turn),
  and every one opens. Then for --seconds, --rate observes a second in all, the agents in turn,
  each with a new token. Every call is answered or told to retry and then answered. Then the audit
  is read back: it holds a `session.opened` for every session and a `policy.decided` for every
  observe answered. Prints the counts and the times; burst.sh stops the server after it and reads
  the audit again.
"""

import argparse
import importlib.util
import json
import os
import pathlib
import signal
import subprocess
import sys
import threading
import time

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parents[1]
D30 = ROOT / "checks" / "30-agent-desktops-observe-and-act" / "desk.py"

# How long after it is told to retry a call is made again, and how long after its first try a call
# that was never answered has failed.
RETRY = 0.5
GIVE_UP = 60.0
# The store's code for "not now": what a call is told when the store was busy or away.
AWAY = "store_away"


def _load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None, f"can't load {path}"
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


d30 = _load("desk30", D30)
m21 = d30.m21
Fail, want = d30.Fail, d30.want


class Agent(d30.Agent):
    """An agent that asks for a token with every call, and says how each call ended."""

    def dev(self, *args):
        out = subprocess.run([m21.dev_bin(), "agent", *args, "--agent-file", self.agent_file],
                             capture_output=True, text=True, timeout=120)
        want(out.returncode == 0, f"salsa-dev agent {args[0]}: {out.stderr[-400:]}")
        return out.stdout

    def once(self, tool, args):
        """One try: ("answered", structuredContent), ("retry", why) or ("failed", why)."""
        got = json.loads(self.dev("token"))
        body = got.get("body")
        if got["status"] != 200:
            said = f"the token request: HTTP {got['status']} {d30.short(body, 300)}"
            again = got["status"] == 503 and isinstance(body, dict) and body.get("error") == "temporarily_unavailable"
            return ("retry" if again else "failed", said)
        token = body["access_token"]
        headers = dict(line.split(": ", 1) for line in
                       self.dev("headers", "--method", "POST", "--url", self.base + "/mcp", "--token", token).splitlines()
                       if ": " in line)
        ns = argparse.Namespace(agent_file=None, token=token, scheme="DPoP", header=[f"DPoP={headers['DPoP']}"],
                                elicit="none", client="salsa-burst")
        r = m21.Caller(m21.oauth.Server(self.base, self.ca), ns).call(tool, args)
        if r["status"] == 200 and r["result_type"] == "complete" and r["is_error"] is False:
            return "answered", r["sc"]
        said = f"{tool}: HTTP {r['status']} {d30.short(r['error'] or r['sc'] or r['body'], 300)}"
        # A refusal before the tool ran names the API's code in the error's data, a tool's error
        # in its structuredContent.
        told = (r["error"] or {}).get("data") if r["error"] else r["sc"]
        again = isinstance(told, dict) and told.get("code") == AWAY and told.get("retryable") is True
        return ("retry" if again else "failed", said)

    def call(self, tool, args):
        """The call, made again while it is told to retry: (structuredContent, seconds, retries)."""
        t0, retries = time.monotonic(), 0
        while True:
            how, got = self.once(tool, args)
            if how == "answered":
                return got, time.monotonic() - t0, retries
            want(how == "retry", f"not answered, and not told to retry: {got}")
            want(time.monotonic() - t0 < GIVE_UP, f"told to retry for {GIVE_UP:.0f} s, last: {got}")
            retries += 1
            time.sleep(RETRY)


def side_by_side(jobs):
    """Runs each of `jobs` in a thread of its own; their results in order. Fails with the first
    failures, and how many there were."""
    results, errors = [None] * len(jobs), []

    def run(i, job):
        try:
            results[i] = job()
        except Exception as e:  # a Fail, or what broke in the thread: said, not lost with it
            errors.append(str(e))

    threads = [threading.Thread(target=run, args=(i, job)) for i, job in enumerate(jobs)]
    for th in threads:
        th.start()
    for th in threads:
        th.join()
    want(not errors, f"{len(errors)} of {len(jobs)} failed: {errors[:3]}")
    return results


def audit(state):
    out = subprocess.run([os.environ["SALSA_BIN"], "audit", "list", "--json", "--limit", "0", "--state-dir", state],
                         capture_output=True, text=True, timeout=120)
    want(out.returncode == 0, f"salsa audit list: {out.stderr[-400:]}")
    return json.loads(out.stdout)["entries"]


def open_args(target, key):
    return {"target": target, "open_key": key, "idle_ttl_ms": 600000}


def stall(o):
    a = Agent(o.state)
    targets = o.targets.split(",")
    got, _, _ = a.call("session_open", open_args(targets[0], "stall-1"))
    handle = got["handle"]
    a.call("observe", {"handle": handle})
    os.kill(o.edge, signal.SIGUSR2)
    t0 = time.monotonic()
    jobs, at = [], 0.0
    # The first meets the stall itself; the others are made while it lasts, and one after it.
    while True:
        jobs.append((lambda at=at: (time.sleep(max(0.0, t0 + at - time.monotonic())),
                                    a.call("observe", {"handle": handle}))[1]))
        if at * 1000 > o.ms:
            break
        at += o.every if at else min(0.5, o.every)
    results = side_by_side(jobs)
    longest = max(s for _, s, _ in results)
    want(longest * 1000 >= o.ms * 0.8,
         f"no call met the stall of {o.ms} ms (did a sync of the edge's take it?): the longest took {longest:.1f} s")
    a.call("session_close", {"handle": handle})
    print(json.dumps({"calls": len(results), "seconds": [round(s, 2) for _, s, _ in results],
                      "retries": sum(r for _, _, r in results)}))


def agents(o):
    targets = o.targets.split(",")
    fleet = [Agent(o.state) for _ in range(o.opens)]
    t0 = time.monotonic()
    opened = side_by_side([
        (lambda i=i, a=a: a.call("session_open", open_args(targets[i % len(targets)], f"burst-{i}")))
        for i, a in enumerate(fleet)])
    open_s = time.monotonic() - t0
    handles = [got["handle"] for got, _, _ in opened]
    want(len(set(handles)) == o.opens, f"{o.opens} opens gave {len(set(handles))} sessions")
    print(f"burst: {o.opens} sessions open in {open_s:.1f} s, {sum(r for _, _, r in opened)} retries", file=sys.stderr)

    calls = int(o.rate * o.seconds)
    start = time.monotonic() + 0.2

    def observe(i):
        time.sleep(max(0.0, start + i / o.rate - time.monotonic()))
        return fleet[i % o.opens].call("observe", {"handle": handles[i % o.opens]})

    observed = side_by_side([(lambda i=i: observe(i)) for i in range(calls)])
    call_s = time.monotonic() - start
    print(f"burst: {calls} observes answered in {call_s:.1f} s, {sum(r for _, _, r in observed)} retries", file=sys.stderr)

    # The audit's writer is a queue: it has until the grace of a stop to write what was answered,
    # and here a few seconds.
    deadline = time.monotonic() + 10
    while True:
        entries = audit(o.state)
        sessions = sum(1 for e in entries if e["action"] == "session.opened" and e["detail"].get("handle") in handles)
        decided = sum(1 for e in entries if e["action"] == "policy.decided" and e["detail"].get("handle") in handles)
        if (sessions >= o.opens and decided >= calls) or time.monotonic() > deadline:
            break
        time.sleep(0.2)
    counts = {}
    for e in entries:
        name = e["action"] + ("" if e["action"] != "policy.decided" else " " + str(e["detail"].get("action")))
        counts[name] = counts.get(name, 0) + 1
    want(sessions == o.opens, f"the audit holds session.opened for {sessions} of {o.opens} sessions: {counts}")
    want(decided == calls, f"the audit holds policy.decided for {decided} observes; {calls} were answered: {counts}")
    times = sorted(s for _, s, _ in observed)
    print(json.dumps({
        "opens": o.opens, "open_s": round(open_s, 1), "open_retries": sum(r for _, _, r in opened),
        "calls": calls, "call_s": round(call_s, 1), "call_retries": sum(r for _, _, r in observed),
        "call_p50_ms": round(times[len(times) // 2] * 1000), "call_max_ms": round(times[-1] * 1000),
        "audit": counts,
    }))


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--state", default=os.environ.get("SALSA_STATE"))
    sub = p.add_subparsers(dest="scenario", required=True)
    s = sub.add_parser("stall")
    s.add_argument("--targets", required=True)
    s.add_argument("--edge", type=int, required=True)
    s.add_argument("--ms", type=int, default=6000)
    s.add_argument("--every", type=float, default=3.0)
    s = sub.add_parser("agents")
    s.add_argument("--targets", required=True)
    s.add_argument("--opens", type=int, default=200)
    s.add_argument("--rate", type=float, default=67.0)
    s.add_argument("--seconds", type=float, default=60.0)
    o = p.parse_args()
    try:
        {"stall": stall, "agents": agents}[o.scenario](o)
    except Fail as e:
        print(f"FAIL: {e}", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
