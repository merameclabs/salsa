#!/usr/bin/env bash
# Gate 03 (black box): a vttest subset through a real 80x24 session.
#   - The 35 screens of menus 1, 2 and 8 must equal the goldens in vttest/, on
#     the gateway (the dev snapshot), and in the client's model, which applies the diffs as a
#     browser would.
#   - Menu 6's report screens must show vttest's own verdicts on Salsa's DSR and DA answers.
# See vttest/README.md for where the goldens come from.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap cleanup EXIT

command -v vttest >/dev/null || fail "vttest is not on PATH (the dev shell provides it)"
out="$GATE_TMP/vttest"
mkdir -p "$out"
start_env

python3 - "$out/script.jsonl" <<'PY'
import json
import sys

MENUS = (("1", 6), ("2", 15), ("8", 14))
steps = [
    {"wait_prompt": True, "timeout_ms": 15000},
    {"type": "vttest -u 24x80.80\r"},
    {"wait": "Enter choice number (0 - 12)", "timeout_ms": 10000},
    {"quiet_ms": 300},
]


def screen(name):
    # After Enter the old screen still says "Push <RETURN>": wait for quiet first.
    return [{"quiet_ms": 400}, {"wait": "Push <RETURN>", "timeout_ms": 10000},
            {"quiet_ms": 400}, {"snapshot": name}, {"type": "\r"}]


for menu, count in MENUS:
    steps.append({"type": menu + "\r"})
    for i in range(1, count + 1):
        steps += screen(f"{menu}.{i}")
    steps += [{"quiet_ms": 400}, {"wait": "Enter choice number (0 - 12)", "timeout_ms": 10000},
              {"quiet_ms": 300}]
steps += [{"type": "6\r"}, {"quiet_ms": 400},
          {"wait": "Enter choice number (0 - 7)", "timeout_ms": 10000}, {"quiet_ms": 300}]
for item in ("3", "4", "5", "6"):
    steps.append({"type": item + "\r"})
    steps += screen(f"6.{item}")
    steps += [{"quiet_ms": 400}, {"wait": "Enter choice number (0 - 7)", "timeout_ms": 10000},
              {"quiet_ms": 300}]
steps += [{"type": "0\r"}, {"quiet_ms": 400},
          {"wait": "Enter choice number (0 - 12)", "timeout_ms": 10000},
          {"type": "0\r"}, {"wait_prompt": True, "timeout_ms": 10000}]
with open(sys.argv[1], "w") as f:
    for s in steps:
        f.write(json.dumps(s) + "\n")
PY

run_script "$out/script.jsonl" "$out" 80x24

python3 - "$out" "$GATE_DIR/vttest" <<'PY'
import json
import pathlib
import sys

out, goldens = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2])
problems = []


def lines_of(name):
    snap = json.load(open(out / f"{name}.json"))
    return snap["gateway"]["lines"], snap["client"]["lines"]


names = sorted((p.stem for p in goldens.glob("*.txt")),
               key=lambda s: [int(x) for x in s.split(".")])
if len(names) != 35:
    problems.append(f"expected 35 goldens, found {len(names)}")
for name in names:
    want = (goldens / f"{name}.txt").read_text().split("\n")[:24]
    gateway, client = lines_of(name)
    if gateway != want:
        diff = [f"row {y + 1}: got {g!r}, want {w!r}"
                for y, (g, w) in enumerate(zip(gateway, want)) if g != w][:4]
        problems.append(f"screen {name} differs from its golden: " + "; ".join(diff))
    if client != gateway:
        rows = [y + 1 for y, (c, g) in enumerate(zip(client, gateway)) if c != g][:6]
        problems.append(f"screen {name}: the client's model differs from the gateway on rows {rows}")

REPORTS = {
    "6.3": ['Report is: <27> [ 0 n  -- means "TERMINAL OK"', "Report is: <27> [ 5 ; 1 R  -- OK"],
    "6.4": ["Report is: <27> [ ? 6 2 ; 2 2 c  VT200 family", "22 = color"],
    "6.5": ["<27> [ > 1 ; 1 0 ; 0 c", "Pp=1 (VT220)"],
    "6.6": ["<27> P ! | 0 0 0 0 0 0 0 0 <27> \\  ok"],
}
for name, wants in REPORTS.items():
    gateway, client = lines_of(name)
    text = "\n".join(gateway)
    for want in wants:
        if want not in text:
            problems.append(f"screen {name} doesn't show {want!r}; it shows:\n{text}")
    if client != gateway:
        problems.append(f"screen {name}: the client's model differs from the gateway")
if problems:
    sys.exit("FAIL:\n  " + "\n  ".join(problems))
print(f"ok: {len(names)} vttest screens equal their goldens, and the report screens say OK")
PY
