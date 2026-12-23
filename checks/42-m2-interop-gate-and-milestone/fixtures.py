#!/usr/bin/env python3
"""Gate 42: real hosts' fixtures. Run with `python3 -I` from the repository root, inside the
dev shell (FreeRDP's oracle builds against its FreeRDP), after a release build.

- testdata/rdp/gfx/hosts/manifest.json lists exactly the .sgfx files in that directory, each with
  its size and SHA-256; each is at most 3 MiB, and all of them at most 12 MiB. README.md there names
  every file. Each is named CELL-PROBE.sgfx, or CELL-WHAT-PROBE.sgfx for a cell's second recording.
- The required ones are there: a `text` fixture of server2016, server2019, server2022 and
  server2025; one with avc444 or avc444v2. (No avc420 one: no Windows Server in the lab sends
  AVC420.)
- Each fixture's cell is a `pass` cell of docs/reports/m2-interop.json, and each `recorded_at` is a
  commit HEAD contains.
- Each replays (`salsa-dev gfx replay`, in its manifest's profile) to its end, with its manifest's
  codecs and picture.
- FreeRDP's oracle (gate 27's differential.sh) agrees with every `text`-profile fixture.

Prints `ok: …`, or every problem as a `FAIL: …` line and exits 1.
"""

import hashlib
import json
import os
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(os.environ.get("REPO_ROOT") or ".").resolve()
HOSTS = ROOT / "testdata" / "rdp" / "gfx" / "hosts"
MANIFEST = HOSTS / "manifest.json"
README = HOSTS / "README.md"
RECORD = ROOT / "docs" / "reports" / "m2-interop.json"
DEV = os.environ.get("SALSA_DEV_BIN") or str(ROOT / "target" / "release" / "salsa-dev")
DIFFERENTIAL = ROOT / "checks" / "27-rdp-windows-codecs" / "differential.sh"
MIB = 1024 * 1024
EACH_MAX, ALL_MAX = 3 * MIB, 12 * MIB
REQUIRED_TEXT = ["server2016", "server2019", "server2022", "server2025"]
KEYS = ["file", "cell", "probe", "profile", "build", "caps", "codecs", "bytes", "sha256",
        "picture_sha256", "recorded_at"]

problems = []


def problem(message):
    problems.append(message)


def recorded_commit(sha):
    """Passes (returncode 0) for a commit HEAD contains, and for one of the history before the
    repository was published, which checks/pre-publication-commits.txt lists."""
    return subprocess.run([sys.executable, "-I", str(ROOT / "tools/checks/recorded_commit.py"), "--repo", str(ROOT), sha],
                          capture_output=True, text=True, stdin=subprocess.DEVNULL)


def finish():
    if problems:
        for p in problems:
            print(f"FAIL: {p}")
        sys.exit(1)


if not MANIFEST.is_file():
    print(f"FAIL: {MANIFEST.relative_to(ROOT)} is missing")
    sys.exit(1)
try:
    manifest = json.loads(MANIFEST.read_text())
except ValueError as e:
    print(f"FAIL: {MANIFEST.relative_to(ROOT)} isn't JSON: {e}")
    sys.exit(1)
if manifest.get("format") != 1 or not isinstance(manifest.get("fixtures"), list):
    print('FAIL: the manifest isn\'t {"format": 1, "fixtures": [...]}')
    sys.exit(1)
fixtures = manifest["fixtures"]

try:
    record = json.loads(RECORD.read_text())
    cells = {c["id"]: c for c in record["cells"]}
except (OSError, ValueError, KeyError, TypeError) as e:
    problem(f"{RECORD.relative_to(ROOT)} can't be read as the matrix's record: {e}")
    cells = {}

readme = README.read_text() if README.is_file() else ""
if not readme:
    problem(f"{README.relative_to(ROOT)} is missing or empty")

# --- The manifest against the files ---------------------------------------------------------------------
on_disk = sorted(p.name for p in HOSTS.glob("*.sgfx"))
listed = []
total = 0
for i, f in enumerate(fixtures):
    if not isinstance(f, dict) or sorted(f) != sorted(KEYS):
        problem(f"fixture {i}: its keys aren't exactly {KEYS}")
        continue
    name = f["file"]
    listed.append(name)
    # A cell's second recording is named CELL-WHAT-PROBE.sgfx (a drag's, say).
    named = re.fullmatch(rf"{re.escape(str(f['cell']))}(-[a-z0-9]+)*-{re.escape(str(f['probe']))}\.sgfx", name)
    if not re.fullmatch(r"[a-z0-9-]+-(text|video|window|epoch|epoch_flags)\.sgfx", name) or not named:
        problem(f"{name}: a fixture is named CELL-PROBE.sgfx or CELL-WHAT-PROBE.sgfx, here cell {f['cell']} "
                f"and probe {f['probe']}")
    if f["profile"] not in ("text", "video"):
        problem(f"{name}: profile {f['profile']!r} isn't text or video")
    if not isinstance(f["codecs"], list) or not f["codecs"]:
        problem(f"{name}: codecs isn't a non-empty list")
    path = HOSTS / name
    if not path.is_file():
        problem(f"{name} is in the manifest but not in {HOSTS.relative_to(ROOT)}")
        continue
    data = path.read_bytes()
    total += len(data)
    if len(data) != f["bytes"]:
        problem(f"{name}: {len(data)} bytes, the manifest says {f['bytes']}")
    if hashlib.sha256(data).hexdigest() != f["sha256"]:
        problem(f"{name}: its SHA-256 isn't the manifest's")
    if len(data) > EACH_MAX:
        problem(f"{name}: {len(data)} bytes, over the {EACH_MAX} a fixture may have")
    if not data.startswith(b"salsa-gfx 1\n"):
        problem(f"{name} isn't a .sgfx recording (no `salsa-gfx 1` line)")
    if name not in readme:
        problem(f"{README.relative_to(ROOT)} doesn't name {name}")
    cell = cells.get(f["cell"])
    if cell is None:
        problem(f"{name}: cell {f['cell']} isn't in the matrix's record")
    elif cell.get("status") != "pass":
        problem(f"{name}: cell {f['cell']} is {cell.get('status')!r} in the record, not pass")
    if not re.fullmatch(r"[0-9a-f]{40}", str(f["recorded_at"])) or \
            recorded_commit(str(f["recorded_at"])).returncode != 0:
        problem(f"{name}: recorded_at {f['recorded_at']!r} isn't a commit HEAD contains")
if total > ALL_MAX:
    problem(f"the fixtures hold {total} bytes, over the {ALL_MAX} allowed")
for name in sorted(set(on_disk) - set(listed)):
    problem(f"{name} is in {HOSTS.relative_to(ROOT)} but not in the manifest")
if len(listed) != len(set(listed)):
    problem("the manifest lists a file twice")

# --- The required ones ----------------------------------------------------------------------------------
good = [f for f in fixtures if isinstance(f, dict) and sorted(f) == sorted(KEYS)]
for cell in REQUIRED_TEXT:
    if not any(f["cell"] == cell and f["probe"] == "text" and f["profile"] == "text" for f in good):
        problem(f"no text fixture of {cell}")
# No avc420 fixture is required. No Windows Server in the lab sends AVC420 (with the AVC GPO they
# send AVC444 or AVC444v2; without AVC444 preferred, no H.264 at all, in a 30 s Video probe with the
# workload's motion).
if not any({"avc444", "avc444v2"} & set(f["codecs"]) for f in good):
    problem("no fixture whose codecs include avc444 or avc444v2")
finish()

# --- Each replays to its picture --------------------------------------------------------------------------
# A fixture with AVC is drawn by salsa frame's H.264 decoder, which is a cargo feature (`h264`) that
# the build that ships doesn't have: there its replay must stop saying so, and nothing else. Gate
# 36's `s1.fixtures.h264` runs this script on the build with it (SALSA_H264_BUILD=1), where every
# fixture replays to its picture.
H264_BUILD = os.environ.get("SALSA_H264_BUILD") == "1"
undecoded = 0
for f in good:
    path = HOSTS / f["file"]
    args = [DEV, "gfx", "replay", str(path), "--json"]
    if f["profile"] == "video":
        args += ["--profile", "video"]
    run = subprocess.run(args, capture_output=True, text=True, stdin=subprocess.DEVNULL)
    try:
        out = json.loads(run.stdout.strip().splitlines()[-1])
    except (ValueError, IndexError):
        problem(f"{f['file']}: salsa-dev gfx replay printed no JSON (exit {run.returncode}): {run.stderr[-400:]}")
        continue
    if not H264_BUILD and any(c.startswith("avc") for c in f["codecs"]):
        if out.get("ended") == "end" or "no H.264 decoder" not in str(out.get("detail")):
            problem(f"{f['file']}: a build without the H.264 decoder ended its replay {out.get('ended')!r}, "
                    f"not at its first H.264 view for want of a decoder: {out.get('detail')}")
        undecoded += 1
        continue
    if run.returncode != 0 or out.get("ended") != "end":
        problem(f"{f['file']}: the replay ended {out.get('ended')!r}: {out.get('detail')}")
        continue
    picture = (out.get("picture") or {}).get("sha256")
    if picture != f["picture_sha256"]:
        problem(f"{f['file']}: the replay's picture {picture} isn't the manifest's {f['picture_sha256']}")
    codecs = sorted((out.get("gfx") or {}).get("codecs") or {})
    if codecs != sorted(f["codecs"]):
        problem(f"{f['file']}: the replay's codecs {codecs} aren't the manifest's {sorted(f['codecs'])}")
finish()

# --- FreeRDP's oracle on the Text fixtures ----------------------------------------------------------------
text = [str(HOSTS / f["file"]) for f in good if f["profile"] == "text"]
run = subprocess.run(["bash", str(DIFFERENTIAL), *text], capture_output=True, text=True,
                     stdin=subprocess.DEVNULL, env={**os.environ, "REPO_ROOT": str(ROOT)})
if run.returncode != 0 or not run.stdout.rstrip().endswith("ok"):
    tail = (run.stdout[-1200:] + run.stderr[-800:]).strip()
    problem(f"FreeRDP's oracle disagrees with a Text fixture (exit {run.returncode}): {tail}")
finish()
print(f"ok: {len(good) - undecoded} fixtures replay to their pictures"
      + (f" ({undecoded} with AVC stop for want of the H.264 decoder, which this build doesn't have)" if undecoded else "")
      + f", {total} bytes in all, and FreeRDP agrees with the {len(text)} Text ones")
