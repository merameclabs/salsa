#!/usr/bin/env bash
# Gate 03 measure: how fast queries are answered. In an 80x24 session (cell 9 x 18, the default
# theme), `salsa-dev query-probe --repeat 200` sends its 42 queries 200 times from inside the
# session. Prints one JSON object:
#   {"rtt_ms":{"p50","p95","max","n"}, "gateway_ms":{"p50","p99","max","n"}, "unanswered":N}
#   - rtt_ms: query-probe's own round trips, through two localhost SSH hops;
#   - gateway_ms: the adapter's query_us (PTY data in to reply queued), from the stats endpoint;
#   - unanswered: queries other than osc52_read whose reply was empty or changed between rounds.
# Everything but the JSON goes to stderr.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap cleanup EXIT

out="$GATE_TMP/query-perf"
mkdir -p "$out"
start_env >&2

python3 - "$out/script.jsonl" "$DEV" "$out/qp.json" <<'PY'
import json
import sys

script, dev, result = sys.argv[1:4]
steps = [
    {"wait_prompt": True, "timeout_ms": 15000},
    {"appearance": {"cell_px": [9, 18]}},
    {"quiet_ms": 300},
    {"type": f"{dev} query-probe --repeat 200 --out {result}; echo QP-$((40+2))-DONE\r"},
    {"wait": "QP-42-DONE", "timeout_ms": 300000},
    {"quiet_ms": 300},
    {"dev": "stats", "save": "stats"},
]
with open(script, "w") as f:
    for s in steps:
        f.write(json.dumps(s) + "\n")
PY

run_script "$out/script.jsonl" "$out" 80x24 >&2

python3 - "$out/qp.json" "$out/stats.json" <<'PY'
import json
import sys

qp = json.load(open(sys.argv[1]))
stats = json.load(open(sys.argv[2]))
q = stats.get("query_us") or {}
if not q.get("n"):
    sys.exit("FAIL: the stats endpoint has no query_us samples")
unanswered = sum(1 for r in qp.get("results", [])
                 if r.get("name") != "osc52_read" and (not r.get("reply") or r.get("stable") is not True))
ms = lambda us: round(us / 1000.0, 4)
print(json.dumps({
    "rtt_ms": qp.get("rtt_ms"),
    "gateway_ms": {"p50": ms(q["p50"]), "p99": ms(q["p99"]), "max": ms(q["max"]), "n": q["n"]},
    "unanswered": unanswered,
}))
PY
