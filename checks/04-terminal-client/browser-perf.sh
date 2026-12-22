#!/usr/bin/env bash
# Gate 04: T3 in the browser and screen-reader mode under a flood. Runs the @t3 and @sr-perf
# Playwright tests on their own, on one worker, and prints their JSON merged. Playwright's own
# output goes to stderr.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
t3="$GATE_TMP/t3.json"
sr="$GATE_TMP/sr-perf.json"
rm -f "$t3" "$sr"
SALSA_T3_OUT="$t3" SALSA_SR_PERF_OUT="$sr" \
  npm --prefix web run e2e -- --grep '@t3|@sr-perf' --workers 1 >&2
[[ -s $t3 ]] || fail "the @t3 test wrote nothing to $t3"
[[ -s $sr ]] || fail "the @sr-perf test wrote nothing to $sr"
jq -s '.[0] * .[1]' "$t3" "$sr"
