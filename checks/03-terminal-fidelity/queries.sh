#!/usr/bin/env bash
# Gate 03 (black box): in a real session, `salsa-dev query-probe` sends each of its queries from
# inside the session and gets exactly the reply fixed below, using the theme and cell size the
# client sent. An OSC 52 read gets no reply. The list here is the probe's built-in list: names,
# order and bytes must match.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap cleanup EXIT

out="$GATE_TMP/queries"
mkdir -p "$out"
start_env

python3 - "$out/script.jsonl" "$DEV" "$out/qp.json" <<'PY'
import json
import sys

script, dev, result = sys.argv[1:4]
# The session's theme: fg, bg, cursor, then palette 0-15 (ghostty-web's defaults except entry 1).
theme = [0x112233, 0xF0E0D0, 0x445566,
         0x000000, 0xAA0011, 0x0DBC79, 0xE5E510, 0x2472C8, 0xBC3FBC, 0x11A8CD, 0xE5E5E5,
         0x666666, 0xF14C4C, 0x23D18B, 0xF5F543, 0x3B8EEA, 0xD670D6, 0x29B8DB, 0xFFFFFF]
steps = [
    {"wait_prompt": True, "timeout_ms": 15000},
    {"appearance": {"theme": theme, "cell_px": [9, 18]}},
    {"quiet_ms": 300},
    # The marker is computed by the shell, so the typed command line never matches it.
    {"type": f"{dev} query-probe --repeat 3 --out {result}; echo QP-$((40+2))-DONE\r"},
    {"wait": "QP-42-DONE", "timeout_ms": 60000},
    {"quiet_ms": 300},
]
with open(script, "w") as f:
    for s in steps:
        f.write(json.dumps(s) + "\n")
PY

run_script "$out/script.jsonl" "$out" 80x24
[[ -s $out/qp.json ]] || fail "query-probe wrote nothing to $out/qp.json"

python3 - "$out/qp.json" <<'PY'
import json
import re
import sys

E = "\x1b"
ST = E + "\\"
# (name, what the program sends before the sentinel, the reply). The conditions: 80x24, cell
# 9x18 px, the theme above, the default policy (clipboard writes denied).
TABLE = [
    ("da1", E + "[c", E + "[?62;22c"),
    ("da1_0", E + "[0c", E + "[?62;22c"),
    ("da2", E + "[>c", E + "[>1;10;0c"),
    ("da3", E + "[=c", E + "P!|00000000" + ST),
    ("dsr", E + "[5n", E + "[0n"),
    ("cpr", E + "[5;10H" + E + "[6n", E + "[5;10R"),
    ("decrqm_dec_set", E + "[?7$p", E + "[?7;1$y"),
    ("decrqm_dec_reset", E + "[?1049$p", E + "[?1049;2$y"),
    ("decrqm_dec_unknown", E + "[?9999$p", E + "[?9999;0$y"),
    ("decrqm_pinned", E + "[?40h" + E + "[?40$p", E + "[?40;2$y"),
    ("decrqm_ansi_irm", E + "[4$p", E + "[4;2$y"),
    ("decrqm_ansi_irm_set", E + "[4h" + E + "[4$p" + E + "[4l", E + "[4;1$y"),
    ("decrqm_ansi_unknown", E + "[99$p", E + "[99;0$y"),
    ("decrqss_sgr", E + "[0;1;31m" + E + "P$qm" + ST + E + "[0m", E + "P1$r0;1;31m" + ST),
    ("decrqss_sgr_rgb", E + "[48;2;1;2;3m" + E + "P$qm" + ST + E + "[0m",
     E + "P1$r0;48:2::1:2:3m" + ST),
    ("decrqss_decscusr", E + "[4 q" + E + "P$q q" + ST + E + "[0 q", E + "P1$r4 q" + ST),
    ("decrqss_decstbm", E + "[5;20r" + E + "P$qr" + ST + E + "[r", E + "P1$r5;20r" + ST),
    ("decrqss_decslrm", E + "[?69h" + E + "[3;40s" + E + "P$qs" + ST + E + "[?69l",
     E + "P1$r3;40s" + ST),
    ("decrqss_decslrm_off", E + "P$qs" + ST, E + "P0$r" + ST),
    ("decrqss_unknown", E + 'P$q"p' + ST, E + "P0$r" + ST),
    ("xtversion", E + "[>q", re.compile(re.escape(E) + r"P>\|salsa \d+\.\d+\.\d+" + re.escape(ST))),
    ("xtgettcap_tn", E + "P+q544E" + ST, E + "P1+r544E=787465726D2D323536636F6C6F72" + ST),
    ("xtgettcap_two", E + "P+q436f;524742" + ST,
     E + "P1+r436F=323536" + ST + E + "P1+r524742=38" + ST),
    ("xtgettcap_smulx", E + "P+q536D756C78" + ST,
     E + "P1+r536D756C78=5C455B343A25703125646D" + ST),
    ("xtgettcap_bool", E + "P+q616D" + ST, E + "P1+r616D" + ST),
    ("xtgettcap_ms", E + "P+q4D73" + ST, E + "P0+r4D73" + ST),
    ("xtgettcap_unknown", E + "P+q78787878" + ST, E + "P0+r78787878" + ST),
    ("kitty_flags", E + "[?u", E + "[?0u"),
    ("kitty_flags_pushed", E + "[>5u" + E + "[?u" + E + "[<u", E + "[?5u"),
    ("osc10", E + "]10;?" + ST, E + "]10;rgb:1111/2222/3333" + ST),
    ("osc11_bel", E + "]11;?\x07", E + "]11;rgb:f0f0/e0e0/d0d0\x07"),
    ("osc12", E + "]12;?" + ST, E + "]12;rgb:4444/5555/6666" + ST),
    ("osc4", E + "]4;1;?" + ST, E + "]4;1;rgb:aaaa/0000/1111" + ST),
    ("osc4_256", E + "]4;196;?" + ST, E + "]4;196;rgb:ffff/0000/0000" + ST),
    ("color_scheme", E + "[?996n", E + "[?997;2n"),
    ("size_px", E + "[14t", E + "[4;432;720t"),
    ("cell_px", E + "[16t", E + "[6;18;9t"),
    ("size_chars", E + "[18t", E + "[8;24;80t"),
    ("title", E + "]2;secret-title" + ST + E + "[21t", E + "]l" + ST),
    ("decrqcra", E + "[2J" + E + "[1;1HABC" + E + "[7;0;1;1;1;3*y", E + "P7!~00C6" + ST),
    ("decrqcra_origin", E + "[2J" + E + "[5;5HX" + E + "[5;7r" + E + "[?69h" + E + "[5;7s"
     + E + "[?6h" + E + "[9;0;1;1;1;1*y" + E + "[?6l" + E + "[r" + E + "[?69l",
     E + "P9!~0058" + ST),
    ("osc52_read", E + "]52;c;?" + ST, ""),
]

doc = json.load(open(sys.argv[1]))
results = doc.get("results")
if not isinstance(results, list):
    sys.exit("FAIL: query-probe's output has no results list")
names = [r.get("name") for r in results]
want = [t[0] for t in TABLE]
if names != want:
    sys.exit(f"FAIL: query-probe's queries are {names}, not the expected {want}")
problems = []
for (name, sent, expect), r in zip(TABLE, results):
    if r.get("sent") != sent:
        problems.append(f"{name}: sent {r.get('sent')!r}, expected {sent!r}")
        continue
    reply = r.get("reply")
    ok = expect.fullmatch(reply or "") if isinstance(expect, re.Pattern) else reply == expect
    if not ok:
        shown = expect.pattern if isinstance(expect, re.Pattern) else expect
        problems.append(f"{name}: replied {reply!r}, expected {shown!r}")
    if r.get("stable") is not True:
        problems.append(f"{name}: the reply changed between repetitions")
if problems:
    sys.exit("FAIL:\n  " + "\n  ".join(problems))
rtt = doc.get("rtt_ms", {})
print(f"ok: {len(TABLE)} queries answered as specified; round trip p50 {rtt.get('p50')} ms, "
      f"p95 {rtt.get('p95')} ms")
PY
