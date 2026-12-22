"""Gate 49: S9's committed record, docs/reports/s9.json, and its report.

- The record has schema 1's keys and types: the commit it measured, the host (an NVIDIA L4), the
  NVENC selftest (`salsa gpu check`'s JSON, all ok, backend nvenc), and software's, P1's and P4's
  measures, each a number.
- T2v and the capacities come from repeated runs (one run's T2v and capacity don't reproduce):
  each column keeps at least 21 runs' T2v (t2v_added_ms_runs), whose mean is its
  t2v_added_ms_p50, and an odd number (at least 3) of searches' capacities (capacity_runs), whose
  medians are its capacities.
- The commit has the broker: an ancestor of HEAD whose tree has crates/salsa-broker.
- The default preset is p1 or p4, and `salsa gpu check --help` gives it as --preset's default.
- Its floors hold: the default preset's text legibility at least 42 dB (T8), its T2v added
  latency at most 20 ms (no worse than software's target), both capacities at least 1 stream.
- `meets` agrees with the numbers (T2v at most 8 ms, at least 50 motion and 100 office streams,
  42 dB).
- docs/reports/s9.md exists, and names the default preset and the GPU.
- The record reproduces: at least MIN_REPEATS repeats of S9 on other instances are committed in
  docs/reports/s9-repeats/, and `s9-compare.py`, beside this file, passes each against the record
  (a record whose repeat on a fresh instance doesn't reproduce it fails).
Run with `python3 -I`, from the repository root.
"""

import json
import os
import pathlib
import re
import subprocess
import sys
from typing import NoReturn

ROOT = pathlib.Path(os.environ.get("REPO_ROOT", ".")).resolve()
RECORD = ROOT / "docs" / "reports" / "s9.json"
REPORT = ROOT / "docs" / "reports" / "s9.md"
SALSA = os.environ.get("SALSA_BIN", str(ROOT / "target" / "release" / "salsa"))
CHECKS = ["load", "caps", "zeroing", "colour", "stream", "keyframe", "layers", "cap", "refine"]
MIN_RUNS = 21
MIN_SEARCHES = 3
MIN_REPEATS = 2
REPEATS = ROOT / "docs" / "reports" / "s9-repeats"
COMPARE = pathlib.Path(__file__).resolve().parent / "s9-compare.py"
COLUMN = {
    "first_frame_ms_p50": "number",
    "t2v_added_ms_p50": "number",
    "text_psnr_min_db": "number",
    "office_cpu_pct": "number",
}


def fail(msg) -> NoReturn:
    sys.exit(f"FAIL: {msg}")


def number(v):
    return isinstance(v, (int, float)) and not isinstance(v, bool)


def column(rec, path):
    col = rec
    for k in path:
        if not isinstance(col, dict) or k not in col:
            fail(f"s9.json has no {'.'.join(path)}")
        col = col[k]
    for k in COLUMN:
        if not number(col.get(k)):
            fail(f"s9.json's {'.'.join(path)}.{k} is {col.get(k)!r}, want a number")
    idr = col.get("idr")
    if not (isinstance(idr, dict) and number(idr.get("bytes_p50")) and idr["bytes_p50"] > 0
            and number(idr.get("encode_ms_p50"))):
        fail(f"s9.json's {'.'.join(path)}.idr is {idr!r}, want bytes_p50 (> 0) and encode_ms_p50")
    cap = col.get("capacity")
    if not (isinstance(cap, dict) and isinstance(cap.get("motion_1080p30"), int)
            and isinstance(cap.get("office_15fps"), int)
            and cap["motion_1080p30"] >= 0 and cap["office_15fps"] >= 0):
        fail(f"s9.json's {'.'.join(path)}.capacity is {cap!r}, want integer motion_1080p30 and office_15fps")
    runs = col.get("t2v_added_ms_runs")
    if not (isinstance(runs, list) and len(runs) >= MIN_RUNS and all(number(r) for r in runs)):
        fail(f"s9.json's {'.'.join(path)}.t2v_added_ms_runs is {runs!r}, want at least {MIN_RUNS} numbers")
    mean = sum(runs) / len(runs)
    if abs(col["t2v_added_ms_p50"] - mean) > 0.051:
        fail(f"s9.json's {'.'.join(path)}.t2v_added_ms_p50 is {col['t2v_added_ms_p50']}, not its runs' mean {mean:.2f}")
    searches = col.get("capacity_runs")
    for k in ("motion_1080p30", "office_15fps"):
        got = searches.get(k) if isinstance(searches, dict) else None
        if not (isinstance(got, list) and len(got) >= MIN_SEARCHES and len(got) % 2 == 1
                and all(isinstance(n, int) and not isinstance(n, bool) and n >= 0 for n in got)):
            fail(f"s9.json's {'.'.join(path)}.capacity_runs.{k} is {got!r}, want an odd number (at least {MIN_SEARCHES}) of counts")
        if cap[k] != median(got):
            fail(f"s9.json's {'.'.join(path)}.capacity.{k} is {cap[k]}, not its searches' median {median(got)}")
    return col


def median(values):
    return sorted(values)[(len(values) - 1) // 2]


def main():
    if not RECORD.is_file():
        fail(f"{RECORD.relative_to(ROOT)} is missing: S9's record, measured on a g6.xlarge")
    try:
        rec = json.loads(RECORD.read_text())
    except ValueError as e:
        fail(f"s9.json isn't JSON: {e}")
    if rec.get("schema") != 1:
        fail(f"s9.json's schema is {rec.get('schema')!r}, want 1")
    if not re.fullmatch(r"\d{4}-\d{2}-\d{2}", str(rec.get("date", ""))):
        fail(f"s9.json's date is {rec.get('date')!r}, want YYYY-MM-DD")

    sha = str(rec.get("sha", ""))
    if not re.fullmatch(r"[0-9a-f]{40}", sha):
        fail(f"s9.json's sha is {sha!r}, want a full commit id")
    # `history`: an ancestor of HEAD. `before`: a commit of the history before the repository was
    # published, which checks/pre-publication-commits.txt lists; its tree isn't here to read.
    where = subprocess.run([sys.executable, "-I", str(ROOT / "tools/checks/recorded_commit.py"), sha],
                           capture_output=True, text=True)
    if where.returncode != 0:
        fail(f"s9.json's sha {sha} isn't an ancestor of HEAD")
    if where.stdout.strip() == "history":
        tree = subprocess.run(["git", "-C", str(ROOT), "ls-tree", "-d", "--name-only", sha, "crates/"],
                              capture_output=True, text=True)
        if "crates/salsa-broker" not in tree.stdout.split():
            fail(f"s9.json's sha {sha} has no crates/salsa-broker: it measured code from before this phase")

    host = rec.get("host")
    if not (isinstance(host, dict) and "L4" in str(host.get("gpu", "")) and str(host.get("driver", "")).strip()
            and isinstance(host.get("instance"), str) and isinstance(host.get("vcpus"), int)):
        fail(f"s9.json's host is {host!r}, want an NVIDIA L4 with its driver, instance and vcpus")

    check = rec.get("check")
    if not (isinstance(check, dict) and check.get("ok") is True and check.get("backend") == "nvenc"
            and [c.get("name") for c in check.get("checks", [])] == CHECKS
            and all(c.get("ok") is True for c in check["checks"])):
        fail(f"s9.json's check isn't `salsa gpu check`'s passing nvenc run: {json.dumps(check)[:800]}")
    if check.get("color") not in ("bt601-limited", "bt709-full") or check.get("layers") not in (1, 2):
        fail(f"s9.json's check has color {check.get('color')!r} and layers {check.get('layers')!r}")

    column(rec, ["software"])
    p1 = column(rec, ["presets", "p1"])
    p4 = column(rec, ["presets", "p4"])

    default = rec.get("default_preset")
    if default not in ("p1", "p4"):
        fail(f"s9.json's default_preset is {default!r}, want p1 or p4")
    want = "p4" if p1["text_psnr_min_db"] < 42 <= p4["text_psnr_min_db"] else "p1"
    if default != want:
        fail(f"s9.json's default_preset is {default}, but the rule (p1 unless its text is under 42 dB where p4's isn't) gives {want}")
    d = rec["presets"][default]
    if d["text_psnr_min_db"] < 42:
        fail(f"the default preset {default}'s text legibility is {d['text_psnr_min_db']} dB, under T8's 42")
    if d["t2v_added_ms_p50"] > 20:
        fail(f"the default preset {default}'s T2v added latency is {d['t2v_added_ms_p50']} ms, over software's 20")
    if d["capacity"]["motion_1080p30"] < 1 or d["capacity"]["office_15fps"] < 1:
        fail(f"the default preset {default} kept up with no stream: {d['capacity']}")

    meets = rec.get("meets")
    computed = {
        "t2v_8ms": d["t2v_added_ms_p50"] <= 8,
        "t5v_motion_50": d["capacity"]["motion_1080p30"] >= 50,
        "t5v_office_100": d["capacity"]["office_15fps"] >= 100,
        "legibility_42db": d["text_psnr_min_db"] >= 42,
    }
    if meets != computed:
        fail(f"s9.json's meets is {meets!r}; the default preset's numbers give {computed!r}")

    help_text = subprocess.run([SALSA, "gpu", "check", "--help"], capture_output=True, text=True).stdout
    if f"[default: {default}]" not in help_text:
        fail(f"`salsa gpu check --help` doesn't give --preset's default as {default}: {help_text[:600]}")

    if not REPORT.is_file():
        fail(f"{REPORT.relative_to(ROOT)} is missing")
    report = REPORT.read_text()
    if default.upper() not in report.upper() or "L4" not in report:
        fail("docs/reports/s9.md doesn't name the default preset and the L4")
    repeats = sorted(REPEATS.glob("*.json")) if REPEATS.is_dir() else []
    if len(repeats) < MIN_REPEATS:
        fail(f"docs/reports/s9-repeats/ has {len(repeats)} repeats of S9, want at least {MIN_REPEATS} (s9.sh on fresh instances)")
    for r in repeats:
        try:
            other = json.loads(r.read_text())
        except ValueError as e:
            fail(f"{r.relative_to(ROOT)} isn't JSON: {e}")
        if other.get("schema") != 1 or not other.get("sha"):
            fail(f"{r.relative_to(ROOT)} isn't an S9 record (schema 1, with its sha)")
    got = subprocess.run([sys.executable, "-I", str(COMPARE), str(RECORD)] + [str(r) for r in repeats],
                         capture_output=True, text=True)
    if got.returncode != 0:
        fail(f"S9's record doesn't reproduce in its repeats (s9-compare.py exited {got.returncode}): "
             f"{(got.stdout + got.stderr)[-2500:]}")
    print(f"ok: S9's record at {sha[:12]}: {host['gpu']}, default {default}, meets {computed}, reproduced by {len(repeats)} repeats")


main()
