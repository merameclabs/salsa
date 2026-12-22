#!/usr/bin/env bash
# Gate 26: an rdp desktop in Chromium (`measure rdp`). Runs the @rdp-perf Playwright test alone, on
# one worker, and prints its JSON. Playwright's own output goes to stderr.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
out="$GATE_TMP/rdp-perf.json"
rm -f "$out"
SALSA_RDP_PERF_OUT="$out" npm --prefix web run e2e -- --grep '@rdp-perf' --workers 1 >&2
[[ -s $out ]] || fail "the @rdp-perf test wrote nothing to $out"
jq -e '(.first_frame_ms | .n >= 10 and (.p50 | type == "number") and (.p95 | type == "number"))
    and (.key_to_present_ms | (.n | type == "number") and (.p50 | type == "number") and (.p95 | type == "number"))' \
  "$out" >/dev/null || fail "unexpected JSON: $(cat "$out")"
cat "$out"
