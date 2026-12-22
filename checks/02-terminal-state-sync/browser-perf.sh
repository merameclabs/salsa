#!/usr/bin/env bash
# Gate 02: run the @perf Playwright test and print the JSON it writes (main-thread long tasks
# during a 5 s flood). Playwright's own output goes to stderr.
set -euo pipefail
out="$GATE_TMP/browser-perf.json"
rm -f "$out"
SALSA_BROWSER_PERF_OUT="$out" npm --prefix web run e2e -- --grep @perf >&2
[[ -s $out ]] || {
  echo "FAIL: the @perf test wrote nothing to $out" >&2
  exit 1
}
cat "$out"
