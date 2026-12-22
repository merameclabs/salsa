#!/usr/bin/env bash
# Gate 28: the race in Chromium (`measure browser`). Runs the @transport-perf Playwright test alone,
# on one worker, and prints its JSON. Playwright's own output goes to stderr.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
out="$GATE_TMP/transport-perf.json"
rm -f "$out"
SALSA_TRANSPORT_PERF_OUT="$out" npm --prefix web run e2e -- --grep '@transport-perf' --workers 1 >&2
[[ -s $out ]] || fail "the @transport-perf test wrote nothing to $out"
jq -e '(.race | .n == 20 and (.webtransport | type == "number"))
    and (.open_ms | (.wss | .n == 10 and (.p50 | type == "number") and (.p95 | type == "number"))
      and (.webtransport | .n == 10 and (.p50 | type == "number") and (.p95 | type == "number")))
    and (.fallback_open_ms | .n == 10 and (.p50 | type == "number") and (.p95 | type == "number"))
    and (.fallback_added_ms | type == "number")' "$out" >/dev/null ||
  fail "unexpected JSON: $(cat "$out")"
cat "$out"
