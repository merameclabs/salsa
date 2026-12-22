#!/usr/bin/env bash
# Gate 34: a page's cost while hidden and away, in Chromium (`measure pt_lifecycle`). Keeps the CPUs
# awake (gate 25's keep_awake: the browser's processes sleep and wake many times a second, and the
# reference machine slows a vCPU that just woke), runs the @lifecycle-perf Playwright test alone on
# one worker, and prints the JSON object it wrote to $SALSA_LIFECYCLE_PERF_OUT:
#   "visible_cpu_pct", "hidden_cpu_pct", "away_cpu_pct": the renderer processes' CPU over each
#   10 s window, as a percentage of one core; "presents_while_hidden" (counted from the display
#   worker's taking the hide); "return_ms": {n, p50, p95}.
# Playwright's own output goes to stderr.
set -euo pipefail
source "$REPO_ROOT/checks/25-v-gateway-h264/lib.sh"
trap cleanup25 EXIT
out="$GATE_TMP/lifecycle-perf.json"
rm -f "$out"
keep_awake
SALSA_LIFECYCLE_PERF_OUT="$out" npm --prefix web run e2e -- --grep '@lifecycle-perf' --workers 1 >&2
let_sleep
[[ -s $out ]] || fail "the @lifecycle-perf test wrote nothing to $out"
jq -e '([.visible_cpu_pct, .hidden_cpu_pct, .away_cpu_pct, .presents_while_hidden] | all(type == "number"))
    and (.return_ms | (.n | type == "number" and . >= 5) and (.p50 | type == "number") and (.p95 | type == "number"))' \
  "$out" >/dev/null || fail "unexpected JSON: $(cat "$out")"
cat "$out"
