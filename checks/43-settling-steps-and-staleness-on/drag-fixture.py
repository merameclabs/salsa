#!/usr/bin/env python3
"""Gate 43: a real host's drag recording is a hosts' fixture, and FreeRDP's oracle agrees with it.
Run with `python3 -I` from the repository root, inside the dev shell (FreeRDP's oracle builds
against its FreeRDP), after a release build.

- testdata/rdp/gfx/hosts/manifest.json lists server2025-drag-text.sgfx: cell server2025, probe and
  profile text, the recording's size and SHA-256, recorded_at the commit the probe
  ran at;
- the file is there with that size and SHA-256, and hosts' README.md names it;
- gate 27's differential.sh (FreeRDP's decoders against salsa frame's surfaces) prints `ok` on it.
  An earlier salsa frame failed it: `surface 1 1254x352 progressive: 5924 of 441408 pixels
  differ, max 54, psnr 47.34 dB: FAIL`.

Gate 42's `s1.fixtures` checks the rest of the manifest (the record, the replay's picture, the
oracle on every Text fixture) and its e2e test the page. Prints `ok: …`, or `FAIL: …` and exits 1.
"""

import hashlib
import json
import os
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(os.environ.get("REPO_ROOT") or ".").resolve()
HOSTS = ROOT / "testdata" / "rdp" / "gfx" / "hosts"
NAME = "server2025-drag-text.sgfx"
SHA256 = "73134223b02c6e3088bac282af93088c92c2ff0af83472bde2f099d86231e00c"
BYTES = 380756
RECORDED_AT = "0db4eb312d1beb09fe8f252fd79348abe7a929b5"
DIFFERENTIAL = ROOT / "checks" / "27-rdp-windows-codecs" / "differential.sh"


def fail(message):
    print(f"FAIL: {message}")
    sys.exit(1)


manifest = {}
try:
    manifest = json.loads((HOSTS / "manifest.json").read_text())
except (OSError, ValueError) as e:
    fail(f"testdata/rdp/gfx/hosts/manifest.json can't be read: {e}")
rows = [f for f in manifest.get("fixtures", []) if isinstance(f, dict) and f.get("file") == NAME]
if len(rows) != 1:
    fail(f"the hosts' manifest lists {NAME} {len(rows)} times, want once")
row = rows[0]
want = {"cell": "server2025", "probe": "text", "profile": "text", "bytes": BYTES, "sha256": SHA256,
        "recorded_at": RECORDED_AT}
wrong = {k: row.get(k) for k, v in want.items() if row.get(k) != v}
if wrong:
    fail(f"{NAME}'s manifest row has {wrong}, want {({k: want[k] for k in wrong})}")
path = HOSTS / NAME
if not path.is_file():
    fail(f"{path.relative_to(ROOT)} is missing")
data = path.read_bytes()
if len(data) != BYTES or hashlib.sha256(data).hexdigest() != SHA256:
    fail(f"{NAME} isn't the recorded file ({len(data)} bytes, sha256 {hashlib.sha256(data).hexdigest()})")
readme = (HOSTS / "README.md").read_text() if (HOSTS / "README.md").is_file() else ""
if NAME not in readme:
    fail(f"testdata/rdp/gfx/hosts/README.md doesn't name {NAME}")

run = subprocess.run(["bash", str(DIFFERENTIAL), str(path)], check=False, capture_output=True, text=True,
                     stdin=subprocess.DEVNULL, env={**os.environ, "REPO_ROOT": str(ROOT)})
if run.returncode != 0 or not run.stdout.rstrip().endswith("ok"):
    lines = [line for line in (run.stdout + run.stderr).splitlines() if "WARN" not in line]
    fail(f"FreeRDP's oracle disagrees with {NAME} (exit {run.returncode}): {' | '.join(lines[-6:])}")
print(f"ok: {NAME} is a hosts' fixture ({BYTES} bytes), and FreeRDP's oracle agrees with salsa frame on it")
