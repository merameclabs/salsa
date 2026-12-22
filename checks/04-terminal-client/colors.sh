#!/usr/bin/env bash
# Gate 04 (black box): colour state. A program sets palette entry 1 and the default foreground,
# background and cursor colours (OSC 4/10/11/12), then resets them. The client never receives a
# colour OSC: the diffs repaint cells with the resolved RGB, Diff.colors carries the default
# colours, an OSC 11 query answers the background the client was sent, and the resets bring back
# the indexed colours and the theme.
set -euo pipefail
source "$REPO_ROOT/checks/03-terminal-fidelity/lib.sh"
trap cleanup EXIT

out="$GATE_TMP/colors"
mkdir -p "$out"
start_env

python3 - "$out/script.jsonl" "$REPO_ROOT/testdata/term/query.sh" <<'PY'
import json
import sys

script, query = sys.argv[1:3]
# The markers are computed by printf, so the typed lines never contain them.
SET = (r"printf '\e]4;1;rgb:12/34/56\a\e]10;rgb:aa/bb/cc\a\e]11;rgb:01/02/03\a"
       r"\e]12;rgb:ff/00/ff\a\e[31mR%sD\e[0m\n' E")
RESET = r"printf '\e]104\a\e]110\a\e]111\a\e]112\aRE%s\n' SET"
steps = [
    {"wait_prompt": True, "timeout_ms": 15000},
    {"type": SET + "\r"},
    {"wait": "RED"},
    {"quiet_ms": 300},
    {"type": f"bash {query}\r"},
    {"wait": "REPLIES"},
    {"quiet_ms": 300},
    {"snapshot": "set"},
    {"type": RESET + "\r"},
    {"wait": "RESET"},
    {"quiet_ms": 300},
]
with open(script, "w") as f:
    for s in steps:
        f.write(json.dumps(s) + "\n")
PY

run_script "$out/script.jsonl" "$out" 80x24 --dump-diffs "$out/diffs.bin"

python3 - "$out" <<'PY'
import json
import pathlib
import re
import sys

out = pathlib.Path(sys.argv[1])
THEME = [0xD4D4D4, 0x1E1E1E, 0xFFFFFF]
SET = [0xAABBCC, 0x010203, 0xFF00FF]
problems = []

data = (out / "diffs.bin").read_bytes()
for osc in (b"\x1b]4;", b"\x1b]10;", b"\x1b]11;", b"\x1b]12;", b"\x1b]104", b"\x1b]110",
            b"\x1b]111", b"\x1b]112"):
    if osc in data:
        problems.append(f"a diff contains {osc!r}: colour OSCs must not reach the client")
# Every SGR that paints RED, in order: the resolved colours first, then SGR 31 after the resets.
paints = [(m.start(), m.group(1).decode()) for m in re.finditer(rb"\x1b\[([0-9;:]*)mRED", data)]
resolved = [at for at, p in paints if "38;2;18;52;86" in p and "48;2;1;2;3" in p]
if not resolved:
    problems.append("no diff paints RED in the resolved palette colour on the resolved background")
elif not any(at > resolved[-1] and "31" in p.split(";") and "38" not in p.split(";")
             and "48" not in p.split(";") for at, p in paints):
    problems.append("after the resets, no diff repaints RED with SGR 31 on the default background")
if b"38;2;170;187;204" not in data:
    problems.append("no diff paints default-colour text in the OSC 10 foreground")

ev = [json.loads(line) for line in (out / "events.jsonl").read_text().splitlines() if line.strip()]
colors = [e.get("colors") for e in ev if e.get("type") == "Diff"]
if not colors or colors[0] != THEME:
    problems.append(f"the first (full) diff's colors were {colors[:1]}, not the theme's {THEME}")
try:
    i = colors.index(SET)
except ValueError:
    problems.append(f"no Diff carried colors {SET}")
else:
    if THEME not in colors[i + 1:]:
        problems.append("no Diff after the resets carried the theme's colours")

snap = json.loads((out / "set.json").read_text())
replies = [l for l in snap["client"]["lines"] if l.startswith("REPLIES")]
if not replies or "bg=rgb:0101/0202/0303" not in replies[-1]:
    problems.append(f"the OSC 11 query answered {replies[-1:] or 'nothing'}, not rgb:0101/0202/0303")

if problems:
    sys.exit("FAIL: " + "\n  ".join(problems))
print("ok: colours resolved into the diffs and Diff.colors, queries agree, resets restore the theme")
PY
