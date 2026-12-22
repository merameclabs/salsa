#!/usr/bin/env python3
"""Gate 42: the lab's records. Run with `python3 -I` from the repository root.

docs/reports/m2-interop.json, the matrix's record:
- `{"format": 1, "cells": [...]}`, with every cell of the matrix exactly once, each with its keys;
- each cell's `measured_at` is a commit HEAD contains, `dirty` is false, and `date` is YYYY-MM-DD;
- `status` is pass, fail, unsupported or not_run; every status but pass has a `reason`;
- a `pass` cell ran its probes: `text` and `video` ended `time`, `oracle.text` is pass,
  `video_replay` is end, its build is named, and every probe of its kind is there (Windows and
  GNOME: text, video, window, epoch and epoch_flags; xrdp: text), each a probe report;
- no probe report keeps `host` or `port` (the target's address);
- server2016, server2019, server2022 and server2025 are pass;
- xrdp is unsupported or pass; a person's cell (existing) is pass, fail or not_run.

docs/reports/m2-density.json, S7 on the reference box:
- `{"format": 1, "measured_at", "dirty": false, "date", "instance", "results"}`, the commit one HEAD
  contains, on an m7i.4xlarge (16 vCPUs, 64 GiB);
- `results` has `density`, `lean`, `full` and `v`, each holding the numbers the earlier gates read
  from those measures, as numbers; the density bench held at least 100 sessions of each class.

Prints `ok: …`, or every problem as a `FAIL: …` line and exits 1.
"""

import json
import os
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(os.environ.get("REPO_ROOT") or ".").resolve()
INTEROP = ROOT / "docs" / "reports" / "m2-interop.json"
DENSITY = ROOT / "docs" / "reports" / "m2-density.json"

CELLS = {
    "server2016": "windows", "server2016-gpo": "windows", "server2019": "windows",
    "server2019-gpo": "windows", "server2022": "windows", "server2022-gpo": "windows",
    "server2025": "windows", "server2025-gpo": "windows", "server2022-gpu": "windows",
    "gnome": "linux", "xrdp": "linux", "krdp": "existing", "windows10": "existing",
    "windows11-24h2": "existing", "windows11-25h2": "existing",
}
REQUIRED_PASS = ["server2016", "server2019", "server2022", "server2025"]
CELL_KEYS = ["id", "kind", "lab", "type", "gpo", "gpu", "build", "measured_at", "dirty", "date",
             "status", "reason", "hc", "probes", "oracle", "video_replay"]
ALL_PROBES = ["text", "video", "window", "epoch", "epoch_flags"]
STATUSES = {"pass", "fail", "unsupported", "not_run"}

problems = []


def problem(message):
    problems.append(message)


def recorded_commit(sha):
    """Passes (returncode 0) for a commit HEAD contains, and for one of the history before the
    repository was published, which checks/pre-publication-commits.txt lists."""
    return subprocess.run([sys.executable, "-I", str(ROOT / "tools/checks/recorded_commit.py"), "--repo", str(ROOT), sha],
                          capture_output=True, text=True, stdin=subprocess.DEVNULL)


def commit_in_head(sha):
    return bool(re.fullmatch(r"[0-9a-f]{40}", str(sha))) and \
        recorded_commit(str(sha)).returncode == 0


def load(path):
    try:
        return json.loads(path.read_text())
    except OSError:
        problem(f"{path.relative_to(ROOT)} is missing")
    except ValueError as e:
        problem(f"{path.relative_to(ROOT)} isn't JSON: {e}")
    return None


def get(obj, dotted):
    for part in dotted.split("."):
        if not isinstance(obj, dict) or part not in obj:
            return None
        obj = obj[part]
    return obj


def is_number(v):
    return isinstance(v, (int, float)) and not isinstance(v, bool)



# --- The matrix's record --------------------------------------------------------------------------------
interop = load(INTEROP)
if interop is not None:
    if interop.get("format") != 1 or not isinstance(interop.get("cells"), list):
        problem('m2-interop.json isn\'t {"format": 1, "cells": [...]}')
    else:
        seen = {}
        for i, c in enumerate(interop["cells"]):
            if not isinstance(c, dict) or sorted(c) != sorted(CELL_KEYS):
                problem(f"cell {i}: its keys aren't exactly {CELL_KEYS}")
                continue
            cid = c["id"]
            if cid in seen:
                problem(f"cell {cid} is in the record twice")
            seen[cid] = c
            if cid not in CELLS:
                problem(f"cell {cid} isn't one of the matrix's")
                continue
            if c["kind"] != CELLS[cid]:
                problem(f"cell {cid}: kind {c['kind']!r}, not {CELLS[cid]!r}")
            status = c["status"]
            if status not in STATUSES:
                problem(f"cell {cid}: status {status!r} isn't one of {sorted(STATUSES)}")
                continue
            for name, report in (c["probes"] if isinstance(c["probes"], dict) else {}).items():
                if isinstance(report, dict) and ("host" in report or "port" in report):
                    problem(f"cell {cid}: its {name} probe keeps the target's host or port")
            if status == "not_run":
                if not (isinstance(c["reason"], str) and c["reason"].strip()):
                    problem(f"cell {cid} is not_run with no reason")
                continue
            if not commit_in_head(c["measured_at"]):
                problem(f"cell {cid}: measured_at {c['measured_at']!r} isn't a commit HEAD contains")
            if c["dirty"] is not False:
                problem(f"cell {cid} was measured on a dirty tree")
            if not re.fullmatch(r"\d{4}-\d{2}-\d{2}", str(c["date"])):
                problem(f"cell {cid}: date {c['date']!r} isn't YYYY-MM-DD")
            if status != "pass" and not (isinstance(c["reason"], str) and c["reason"].strip()):
                problem(f"cell {cid} is {status} with no reason")
            if status == "unsupported" and cid != "xrdp":
                problem(f"cell {cid} is unsupported: only xrdp is refused by design")
            if status != "pass":
                continue
            if not (isinstance(c["build"], str) and c["build"].strip()):
                problem(f"cell {cid} passed with no build named")
            probes = c["probes"] if isinstance(c["probes"], dict) else {}
            want = ["text"] if cid == "xrdp" else ALL_PROBES
            for name in want:
                report = probes.get(name)
                if not isinstance(report, dict) or "ended" not in report or "gfx" not in report:
                    problem(f"cell {cid}: no {name} probe report")
            for name in ("text", "video"):
                if name in want and get(probes, f"{name}.ended") != "time":
                    problem(f"cell {cid} passed, but its {name} probe ended {get(probes, f'{name}.ended')!r}")
            if get(probes, "text.gfx.caps") is None:
                problem(f"cell {cid} passed with no caps in its text probe")
            if get(c, "oracle.text") != "pass":
                problem(f"cell {cid} passed, but oracle.text is {get(c, 'oracle.text')!r}")
            if cid != "xrdp" and c["video_replay"] != "end":
                problem(f"cell {cid} passed, but video_replay is {c['video_replay']!r}")
            if cid != "xrdp" and not isinstance(get(probes, "window.window"), dict):
                problem(f"cell {cid}: its window probe has no window")
            if cid != "xrdp" and not isinstance(get(probes, "epoch.epoch"), dict):
                problem(f"cell {cid}: its epoch probe has no epoch")
        for cid in CELLS:
            if cid not in seen:
                problem(f"cell {cid} isn't in the record")
        for cid in REQUIRED_PASS:
            if cid in seen and seen[cid].get("status") != "pass":
                problem(f"cell {cid} is {seen[cid].get('status')!r}; it must pass")
        if "xrdp" in seen and seen["xrdp"].get("status") not in ("unsupported", "pass"):
            problem(f"cell xrdp is {seen['xrdp'].get('status')!r}, not unsupported or pass")

# --- S7 on the reference box ----------------------------------------------------------------------------
NUMBERS = {
    "density": ["sessions", "terminal_session_pss_mb.p50", "terminal_session_pss_mb.p99",
                "agent_session_pss_mb.p50", "agent_session_pss_mb.p99", "relay.vcpu_per_gbps"],
    "lean": ["adapter_cpu_pct", "adapter_pss_mb", "gateway_ms.p50", "gateway_ms.p95", "fps"],
    "full": ["progressive_decode_ms.p50", "frame_mb", "fps"],
    "v": ["encode_cpu_pct", "frame_cpu_pct", "frame_mb", "encode_pss_mb"],
}
density = load(DENSITY)
if density is not None:
    if sorted(density) != sorted(["format", "measured_at", "dirty", "date", "instance", "results"]) or \
            density.get("format") != 1:
        problem('m2-density.json isn\'t {"format": 1, "measured_at", "dirty", "date", "instance", "results"}')
    else:
        if not commit_in_head(density["measured_at"]):
            problem(f"m2-density.json: measured_at {density['measured_at']!r} isn't a commit HEAD contains")
        if density["dirty"] is not False:
            problem("m2-density.json was measured on a dirty tree")
        if not re.fullmatch(r"\d{4}-\d{2}-\d{2}", str(density["date"])):
            problem(f"m2-density.json: date {density['date']!r} isn't YYYY-MM-DD")
        inst = density["instance"] if isinstance(density["instance"], dict) else {}
        if inst.get("type") != "m7i.4xlarge" or inst.get("vcpus") != 16 or inst.get("memory_gib") != 64 \
                or not str(inst.get("cpu") or "").strip():
            problem(f"m2-density.json: the instance isn't the m7i.4xlarge reference box with its CPU named: {inst}")
        results = density["results"] if isinstance(density["results"], dict) else {}
        for key, fields in NUMBERS.items():
            for field in fields:
                if not is_number(get(results.get(key), field)):
                    problem(f"m2-density.json: results.{key}.{field} isn't a number")
        if is_number(get(results.get("density"), "sessions")) and results["density"]["sessions"] < 100:
            problem(f"m2-density.json: the density bench held {results['density']['sessions']} sessions, under 100")

if problems:
    for p in problems:
        print(f"FAIL: {p}")
    sys.exit(1)
cells = (interop or {}).get("cells") or []
print(f"ok: {len(cells)} cells ({sum(c['status'] == 'pass' for c in cells)} pass), and S7's numbers from "
      f"{((density or {}).get('instance') or {}).get('type')}")
