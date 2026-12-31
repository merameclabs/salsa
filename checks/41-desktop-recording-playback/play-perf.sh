#!/usr/bin/env bash
# Gate 41: playback's performance (`measure play`), every CPU kept awake (gate 25's keep_awake:
# the browser's processes sleep and wake many times a second, and the reference machine slows a
# vCPU that just woke: tools/keep-awake). Prints one JSON object that merges:
# - `salsa-dev bench playback --json`: "recording_bytes", "records_first_byte_ms", "records_mb_s"
#   and "records_rss_mb";
# - the @play-perf Playwright test, alone on one worker, through $SALSA_PLAY_PERF_OUT:
#   "ready_ms": {n, p50, p95}, "ff_x", "seek_back_ms": {n, p50, p95}, "presents_ratio" and
#   "frames" (the recording's FrameEnds).
# Playwright's and the bench's own output go to stderr.
set -euo pipefail
source "$REPO_ROOT/checks/25-v-gateway-h264/lib.sh"
trap cleanup25 EXIT
out="$GATE_TMP/play-perf.json"
bench="$GATE_TMP/play-bench.json"
rm -f "$out" "$bench"
keep_awake
"$DEV" bench playback --json >"$bench" || fail "salsa-dev bench playback failed"
SALSA_PLAY_PERF_OUT="$out" npm --prefix web run e2e -- --grep '@play-perf' --workers 1 >&2
let_sleep
[[ -s $out ]] || fail "the @play-perf test wrote nothing to $out"
jq -e '(.recording_bytes | type == "number") and .recording_bytes >= 60000000
    and ([.records_first_byte_ms, .records_mb_s, .records_rss_mb] | all(type == "number"))' "$bench" >/dev/null ||
  fail "unexpected bench JSON: $(cat "$bench")"
jq -e 'def stat: (.n | type == "number") and (.p50 | type == "number") and (.p95 | type == "number");
    (.ready_ms | stat and .n >= 5) and (.seek_back_ms | stat)
    and ([.ff_x, .presents_ratio, .frames] | all(type == "number")) and .frames >= 100' "$out" >/dev/null ||
  fail "unexpected JSON: $(cat "$out")"
jq -s '.[0] * .[1]' "$bench" "$out"
