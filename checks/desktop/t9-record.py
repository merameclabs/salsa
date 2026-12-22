#!/usr/bin/env python3
"""docs/reports/t9-density.json is T9's record from a 16-vCPU machine in the AWS lab (an
m7i.4xlarge, 64 GB), as the lab's density run (`--measure t9`) printed it:

    {"format": 1, "measured_at", "dirty", "date", "instance": {"type", "vcpus", "memory_gib", "cpu"},
     "desktops": {"type", "vcpus"}, "results": {"t9": {"paced": {...}, "full_rate": {...}, "floor_ratio"}}}

`paced` and `full_rate` are checks/desktop/t9.py's objects; `desktops` is the machine that served
the desktops, when it wasn't the instance (--desktops). It passes when the record has that
shape, was measured at a commit HEAD contains, on a clean tree, on that instance, with at least
SESSIONS agents' sessions held at once under paced recording, every one of them paced by the floor
and none under full-rate recording, each agent's call every 3 s kept up (a client that fell behind
would have asked less of Salsa), and meets T9 (docs/PLAN.md): at least 200 agents per 16 vCPU with
paced recording, full-rate recording measured too, observe-after-act at most 100 ms over its
settle at p50. The full-rate run may hold fewer sessions (--full-rate-sessions: as many as the
desktops' machine draws at full rate), and its hosts did draw at full rate: under the floor they
drew at most FLOOR_RATIO of it, as on the reference machine (`t9_floor_ratio`). It prints each
problem and exits 1.
"""

import json
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
RECORD = ROOT / "docs" / "reports" / "t9-density.json"
SESSIONS = 200  # T9's count, held on the box at once under paced recording
FLOOR_RATIO = 0.3  # the hosts' frames under the floor over those at full rate, at most
RUN = {"sessions", "seconds", "cpu_cores_per_session", "agents_per_16_vcpu", "pss_mb_per_session",
       "desktop_cores_per_session", "client_cores", "host_fps", "act_overhead_ms", "observe_ms", "pacing"}


def number(v):
    return isinstance(v, (int, float)) and not isinstance(v, bool)


def main():
    problems = []
    try:
        rec = json.loads(RECORD.read_text())
    except (OSError, ValueError) as e:
        sys.exit(f"FAIL: {RECORD.relative_to(ROOT)}: {e}")
    if not (isinstance(rec, dict) and rec.get("format") == 1
            and set(rec) - {"desktops"} == {"format", "measured_at", "dirty", "date", "instance", "results"}):
        sys.exit('FAIL: the record isn\'t {"format": 1, "measured_at", "dirty", "date", "instance", "results"}, '
                 'with "desktops" or without')
    away = "desktops" in rec  # the desktops on another machine: their CPU isn't read
    if away and not (isinstance(rec["desktops"], dict) and isinstance(rec["desktops"].get("type"), str)
                     and isinstance(rec["desktops"].get("vcpus"), int)):
        problems.append(f"desktops isn't a machine's type and vcpus: {rec['desktops']}")
    sha = str(rec["measured_at"])
    # In the history, or of the history before the repository was published (recorded_commit.py).
    if not re.fullmatch(r"[0-9a-f]{40}", sha) or subprocess.run(
            [sys.executable, "-I", str(ROOT / "tools/checks/recorded_commit.py"), sha],
            stdin=subprocess.DEVNULL, capture_output=True).returncode:
        problems.append(f"measured_at {sha!r} isn't a commit HEAD contains")
    if rec["dirty"] is not False:
        problems.append("it was measured on a dirty tree")
    if not re.fullmatch(r"\d{4}-\d\d-\d\d", str(rec["date"])):
        problems.append(f"date {rec['date']!r} isn't YYYY-MM-DD")
    inst = rec["instance"]
    if not (isinstance(inst, dict) and inst.get("type") == "m7i.4xlarge" and inst.get("vcpus") == 16
            and inst.get("memory_gib") == 64 and isinstance(inst.get("cpu"), str) and inst["cpu"]):
        problems.append(f"the instance isn't the m7i.4xlarge reference box with its CPU named: {inst}")
    t9 = rec["results"].get("t9") if isinstance(rec["results"], dict) else None
    if not (isinstance(t9, dict) and set(t9) == {"paced", "full_rate", "floor_ratio"} and number(t9["floor_ratio"])):
        sys.exit('FAIL: results.t9 isn\'t {"paced", "full_rate", "floor_ratio"}')
    for name, pacing in (("paced", "floor"), ("full_rate", "frame")):
        run = t9[name]
        if not (isinstance(run, dict) and set(run) == RUN):
            problems.append(f"results.t9.{name}'s members are {sorted(run) if isinstance(run, dict) else run}")
            continue
        for key in ("cpu_cores_per_session", "agents_per_16_vcpu", "pss_mb_per_session", "client_cores", "host_fps"):
            if not (number(run[key]) and run[key] > 0):
                problems.append(f"results.t9.{name}.{key} is {run[key]!r}")
        beside = run["desktop_cores_per_session"]
        if not (beside is None if away else number(beside) and beside > 0):
            problems.append(f"results.t9.{name}.desktop_cores_per_session is {beside!r}")
        if not (isinstance(run["sessions"], int) and run["sessions"] >= (SESSIONS if name == "paced" else 1)):
            problems.append(f"results.t9.{name} held {run['sessions']} sessions"
                            + (f", under {SESSIONS}" if name == "paced" else ""))
            continue
        if run["pacing"] != {pacing: run["sessions"]}:
            problems.append(f"results.t9.{name}.pacing is {run['pacing']}, not every session's `{pacing}`")
        acts = run["act_overhead_ms"]
        if not (isinstance(acts, dict) and number(acts.get("p50")) and isinstance(acts.get("n"), int) and acts["n"] >= 10):
            problems.append(f"results.t9.{name}.act_overhead_ms is {acts}")
        elif acts["p50"] > 100:
            problems.append(f"T9: observe-after-act is {acts['p50']} ms over its settle at p50 ({name}), over 100")
        else:
            observes = run["observe_ms"].get("n") if isinstance(run["observe_ms"], dict) else None
            calls = (observes or 0) + acts["n"]
            if not (number(run["seconds"]) and calls >= 0.95 * run["sessions"] * run["seconds"] / 3):
                problems.append(f"results.t9.{name}: {calls} calls in {run['seconds']} s, under one every 3 s "
                                f"for each of {run['sessions']} agents")
    if t9["floor_ratio"] > FLOOR_RATIO:
        problems.append(f"floor_ratio is {t9['floor_ratio']}, over {FLOOR_RATIO}: the full-rate run's hosts didn't draw "
                        "at full rate (too many desktops for their machine's CPU?)")
    paced = t9["paced"]
    if isinstance(paced, dict) and number(paced.get("agents_per_16_vcpu")) and paced["agents_per_16_vcpu"] < 200:
        problems.append(f"T9: {paced['agents_per_16_vcpu']} agents per 16 vCPU with paced recording, under 200")
    if problems:
        for text in problems:
            print(f"FAIL: t9-density.json: {text}", file=sys.stderr)
        sys.exit(1)
    full = t9["full_rate"]
    print(f"ok: T9 on {inst['type']} ({inst['cpu']}), {paced['sessions']} sessions: {paced['agents_per_16_vcpu']} agents "
          f"per 16 vCPU with paced recording, {full['agents_per_16_vcpu']} at full rate ({full['sessions']} sessions); "
          f"observe-after-act {paced['act_overhead_ms']['p50']} ms over its settle at p50")


if __name__ == "__main__":
    main()
