#!/usr/bin/env bash
# Gate 24: the desktop's performance in Chromium. Runs the @desktop-perf Playwright test alone, on
# one worker, and prints its JSON. Playwright's own output goes to stderr.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
out="$GATE_TMP/desktop-perf.json"
rm -f "$out"
SALSA_DESKTOP_PERF_OUT="$out" npm --prefix web run e2e -- --grep '@desktop-perf' --workers 1 >&2
[[ -s $out ]] || fail "the @desktop-perf test wrote nothing to $out"
jq -e '(.first_frame_ms | .n >= 10 and (.p50 | type == "number") and (.p95 | type == "number"))
    and (.key_to_present_ms | (.n | type == "number") and (.p50 | type == "number") and (.p95 | type == "number"))
    and (.adapter_pss_mb | type == "number")' "$out" >/dev/null || fail "unexpected JSON: $(cat "$out")"
cat "$out"
