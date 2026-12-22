#!/usr/bin/env bash
# Gate 33: passthrough in Chromium (`measure pt`). Keeps the CPUs awake (gate 25's keep_awake: the
# browser's processes sleep and wake many times a second, and the reference machine slows a vCPU
# that just woke), runs the @pt-perf Playwright tests alone on one worker, and prints the JSON
# object their two tests merged into $SALSA_PT_PERF_OUT:
#   test 7: "first_frame_ms": {n, p50, p95}, "key_to_present_ms": {n, p50, p95}
#   test 8: "client_cpu_pct", "gpu_cpu_pct", "frame_ms": {n, p50, p95}, "fps", "pool", "renderer"
# Playwright's own output goes to stderr.
set -euo pipefail
source "$REPO_ROOT/checks/25-v-gateway-h264/lib.sh"
trap cleanup25 EXIT
out="$GATE_TMP/pt-perf.json"
rm -f "$out"
keep_awake
SALSA_PT_PERF_OUT="$out" npm --prefix web run e2e -- --grep '@pt-perf' --workers 1 >&2
let_sleep
[[ -s $out ]] || fail "the @pt-perf tests wrote nothing to $out"
jq -e 'def stat: (.n | type == "number") and (.p50 | type == "number") and (.p95 | type == "number");
    (.first_frame_ms | stat and .n >= 10) and (.key_to_present_ms | stat)
    and (.frame_ms | stat and .n >= 100)
    and ([.client_cpu_pct, .gpu_cpu_pct, .fps, .pool] | all(type == "number"))
    and (.renderer | type == "string")' "$out" >/dev/null || fail "unexpected JSON: $(cat "$out")"
cat "$out"
