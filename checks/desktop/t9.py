#!/usr/bin/env python3
"""T9 on the reference machine (docs/PLAN.md's T9): agents' rdp desktops at 1280 x 800, Text
profile with SMALL_CACHE, each agent observing once every 3 s and acting once every 9 s, while its
desktop's own ticker changes the screen 4 times a second. On gate 43's agent43.py (and through it
gate 30's desk.py), loaded by path. Run with `python3 -I` by t9.sh, against the `salsa serve --dev`
whose state directory is --state, with $SALSA_URL, $SALSA_BIN and $SALSA_PID set.

    t9.py --state DIR --targets T1,T2,... [--seconds S] [--desktops PID,PID,...]

The sessions are opened side by side, 16 at a time; then every agent runs its loop at once for S
seconds (60 by default), each in a thread of its own: an observe with no settle every 3 s, and every
third tick an act instead (one key, `return: screenshot`, the default settle). It prints one JSON
object:

- `sessions`, `seconds`;
- `cpu_cores_per_session`: the CPU time (`utime` + `stime`) of salsa serve and every process under
  it (the edge, the keys process, the dialer, each session's adapter, `salsa frame` and `salsa
  encode`) over the run, divided by its wall time and the sessions. The desktops' own processes (Xvfb,
  the shadow servers, the xterms) and this client aren't counted;
- `desktop_cores_per_session`: the same for --desktops' processes and all under them, with the
  children they reaped (a ticker's `date`s), and `client_cores`: this client's, with the `salsa-dev
  agent headers` it ran for each call. With Salsa's they say how full the box was (the lab's run
  holds 200 desktops beside Salsa); neither counts in `agents_per_16_vcpu`. The first is null
  without --desktops;
- `agents_per_16_vcpu`: 16 / `cpu_cores_per_session`;
- `pss_mb_per_session`: each session's adapter PSS plus its `salsa frame`'s PSS and memfd, from the
  dev stats at the end, averaged;
- `host_fps`: the GFX frames the adapters received, a second per session (the ack floor's pace);
- `act_overhead_ms` {n, p50, p95}: each act's call time less its settle's `waited_ms`: what an
  observe after an act costs beyond the settle (T9: at most 100 ms at p50);
- `observe_ms` {n, p50, p95}: each observe's call time;
- `pacing`: the sessions' `video.pacing` at the end, counted.
"""

import argparse
import importlib.util
import json
import os
import pathlib
import subprocess
import sys
import threading
import time

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parents[1]
A43 = ROOT / "checks" / "43-settling-steps-and-staleness-on" / "agent43.py"
FLOOR = HERE / "ack-floor.py"


def _load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None, f"can't load {path}"
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


a43 = _load("agent43", A43)
floor = _load("ackfloor", FLOOR)
d30 = a43.d30
m21 = d30.m21
Fail, want, must = d30.Fail, d30.want, d30.must
TICK = 3.0  # an observe every 3 s
ACT_EVERY = 3  # every third tick, an act instead
OPEN_AT_ONCE = 16  # sessions opening at a time, before the measure
TOKEN_FOR = 300  # s an agent keeps an access token (it lasts 600)
HZ = os.sysconf("SC_CLK_TCK")


def descendants(root):
    """root and every process under it, by /proc's ppid."""
    kids = {}
    for p in pathlib.Path("/proc").iterdir():
        if not p.name.isdigit():
            continue
        try:
            stat = (p / "stat").read_text()
        except OSError:
            continue
        ppid = int(stat[stat.rindex(")") + 2:].split()[1])
        kids.setdefault(ppid, []).append(int(p.name))
    out, todo = [], [root]
    while todo:
        pid = todo.pop()
        out.append(pid)
        todo.extend(kids.get(pid, []))
    return out


def cpu_seconds(pids, reaped=False):
    """The processes' CPU time; with `reaped`, that of the children they waited for too."""
    total = 0.0
    for pid in pids:
        try:
            stat = pathlib.Path(f"/proc/{pid}/stat").read_text()
        except OSError:
            continue
        fields = stat[stat.rindex(")") + 2:].split()
        total += sum(int(f) for f in fields[11:15 if reaped else 13]) / HZ
    return total


def desktop_pids(roots):
    return sorted({pid for root in roots for pid in descendants(root)})


def summary(xs):
    xs = sorted(xs)
    if not xs:
        return {"n": 0, "p50": None, "p95": None}
    pick = lambda q: round(xs[min(len(xs) - 1, int(q * len(xs)))], 1)
    return {"n": len(xs), "p50": pick(0.5), "p95": pick(0.95)}


class Held(d30.Agent):
    """An agent that keeps its access token, as an MCP host does: a token every TOKEN_FOR s, and
    for each call a proof alone. desk.py's Agent asks for a token with every call, which doubles
    what the server does for one and writes to the store four times where a host's call writes
    once: 200 of them, a call every 3 s each, ran SQLite out of its 5 s wait on the reference
    box's disk (a commit there is 4 ms)."""

    def __init__(self, state):
        super().__init__(state)
        self.token, self.token_at = None, 0.0

    def headers(self, *more):
        out = subprocess.run([m21.dev_bin(), "agent", "headers", "--agent-file", self.agent_file, "--method", "POST",
                              "--url", self.base + "/mcp", *more], capture_output=True, text=True, timeout=30)
        want(out.returncode == 0, f"salsa-dev agent headers: {out.stderr[-400:]}")
        h = dict(line.split(": ", 1) for line in out.stdout.splitlines() if ": " in line)
        want(h.get("Authorization", "").startswith("DPoP ") and h.get("DPoP"),
             f"salsa-dev agent headers printed {sorted(h)}")
        return h

    def call(self, tool, args):
        if self.token is None or time.monotonic() - self.token_at > TOKEN_FOR:
            h = self.headers()
            self.token, self.token_at = h["Authorization"].removeprefix("DPoP "), time.monotonic()
        else:
            h = self.headers("--token", self.token)
        ns = argparse.Namespace(agent_file=None, token=self.token, scheme="DPoP", header=[f"DPoP={h['DPoP']}"],
                                elicit="none", client="salsa-t9")
        return d30.Result(m21.Caller(m21.oauth.Server(self.base, self.ca), ns).call(tool, args))


def agent_loop(a, handle, seconds, start, out, errors):
    tick = 0
    try:
        while True:
            at = start + tick * TICK
            if at - start >= seconds:
                return
            time.sleep(max(0.0, at - time.monotonic()))
            if tick % ACT_EVERY == ACT_EVERY - 1:
                r = a.call("act", {"handle": handle, "actions": [{"type": "key", "keys": "a"}]})
                got = must(r, f"{handle}'s act")
                s = got["observation"]["settle"]
                out["acts"].append(r.ms - s["waited_ms"])
            else:
                r = a.call("observe", {"handle": handle})
                must(r, f"{handle}'s observe")
                out["observes"].append(r.ms)
            tick += 1
    except Fail as e:
        errors.append(str(e))


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--state", default=os.environ.get("SALSA_STATE"))
    p.add_argument("--targets", required=True)
    p.add_argument("--seconds", type=float, default=60)
    p.add_argument("--desktops", default="")
    o = p.parse_args()
    targets = o.targets.split(",")
    desktops = [int(pid) for pid in o.desktops.split(",") if pid]
    try:
        # The sessions open side by side, each in a thread with an agent of its own: one after the
        # other they took about 45 s of each run's 100 to 116, and none of it is measured (the
        # window starts 2 s after the last is open). OPEN_AT_ONCE of them at a time: T9 is the
        # agents' steady pace, and 200 opens in one second are another matter (on SQLite 44 of
        # them were refused, "the store failed", its 5 s wait for the database's lock run out).
        t_open = time.monotonic()
        opened = [None] * len(targets)
        open_errors = []
        opening = threading.Semaphore(OPEN_AT_ONCE)

        def open_one(i, t):
            try:
                b = Held(o.state)
                with opening:
                    _, got = a43.opened(b, t, f"session_open on {t}")
                    # The first act on the xterm: the pointer over it, which takes the keys (no
                    # window manager).
                    must(b.call("act", {"handle": got["handle"], "space": "screen", "return": "none",
                                        "actions": [a43.click(200, 200)]}), "a click on the xterm")
                opened[i] = (b, got["handle"], floor.sid_of(o.state, got["handle"]))
            except Exception as e:  # a Fail, or what broke in the thread: said, not lost with it
                open_errors.append(f"{t}: {e}")

        openers = [threading.Thread(target=open_one, args=(i, t)) for i, t in enumerate(targets)]
        for th in openers:
            th.start()
        for th in openers:
            th.join()
        want(not open_errors and all(opened), f"{len(open_errors)} sessions didn't open: {open_errors[:3]}")
        sessions = list(opened)
        print(f"t9: {len(sessions)} sessions open in {time.monotonic() - t_open:.1f} s", file=sys.stderr)
        time.sleep(2)
        root = int(os.environ["SALSA_PID"])
        before = {sid: floor.stats(sid) for _, _, sid in sessions}
        pids = descendants(root)
        dpids = desktop_pids(desktops)
        d0, own0 = cpu_seconds(dpids, reaped=True), sum(os.times()[:4])
        c0, t0 = cpu_seconds(pids), time.monotonic()
        out = {"acts": [], "observes": []}
        errors = []
        start = time.monotonic() + 0.5
        threads = [threading.Thread(target=agent_loop, args=(b, h, o.seconds, start + i * TICK / len(sessions),
                                                             out, errors)) for i, (b, h, _) in enumerate(sessions)]
        for th in threads:
            th.start()
        for th in threads:
            th.join()
        want(not errors, f"{len(errors)} agents failed: {errors[:3]}")
        # Processes started meanwhile count too; one that ended took its time with it.
        pids = sorted(set(pids) | set(descendants(root)))
        c1, t1 = cpu_seconds(pids), time.monotonic()
        d1, own1 = cpu_seconds(sorted(set(dpids) | set(desktop_pids(desktops))), reaped=True), sum(os.times()[:4])
        after = {sid: floor.stats(sid) for _, _, sid in sessions}
        n = len(sessions)
        per = (c1 - c0) / (t1 - t0) / n
        pss = [(s["pss_kb"] + s["video"]["frame"]["pss_kb"] + s["video"]["frame"]["memfd_kb"]) / 1024
               for s in after.values()]
        fps = [(after[sid]["gfx"]["frames"] - before[sid]["gfx"]["frames"]) / (t1 - t0) for _, _, sid in sessions]
        pacing = {}
        for s in after.values():
            pacing[s["video"]["pacing"]] = pacing.get(s["video"]["pacing"], 0) + 1
        small = all(s["gfx"]["small_cache"] for s in after.values())
        want(small, "a session isn't held to SMALL_CACHE")
        t_close = time.monotonic()
        for b, h, _ in sessions:
            a43.close(b, h)
        print(f"t9: {n} sessions closed in {time.monotonic() - t_close:.1f} s", file=sys.stderr)
        print(json.dumps({
            "sessions": n,
            "seconds": round(t1 - t0, 1),
            "cpu_cores_per_session": round(per, 4),
            "agents_per_16_vcpu": round(16 / per) if per > 0 else None,
            "pss_mb_per_session": round(sum(pss) / n, 1),
            "desktop_cores_per_session": round((d1 - d0) / (t1 - t0) / n, 4) if desktops else None,
            "client_cores": round((own1 - own0) / (t1 - t0), 2),
            "host_fps": round(sum(fps) / n, 2),
            "act_overhead_ms": summary(out["acts"]),
            "observe_ms": summary(out["observes"]),
            "pacing": pacing,
        }))
    except Fail as e:
        print(f"FAIL: {e}", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
