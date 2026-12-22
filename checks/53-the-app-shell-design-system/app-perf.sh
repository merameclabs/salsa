#!/usr/bin/env bash
# Gate 53: the app's home and a terminal's first picture (`measure app`). Runs the @app-perf
# Playwright test alone, on one worker, with every CPU kept awake (tools/keep-awake), checks its
# JSON's shape (20 of each, the first two left out) and prints it. Playwright's own output goes to
# stderr.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
out="$GATE_TMP/app-perf.json"
rm -f "$out"
awake="$GATE_TMP/app-perf.awake"
python3 "$REPO_ROOT/tools/keep-awake" 800 >"$awake" 2>&1 &
awake_pid=$!
trap 'kill "$awake_pid" 2>/dev/null || true; wait "$awake_pid" 2>/dev/null || true' EXIT
for ((i = 0; i < 100; i++)); do # up to 10 s
  [[ $(head -n 1 "$awake" 2>/dev/null) == "awake "* ]] && break
  sleep 0.1
done
[[ $(head -n 1 "$awake" 2>/dev/null) == "awake "* ]] ||
  fail "tools/keep-awake didn't start its loops: $(head -c 300 "$awake")"
SALSA_APP_PERF_OUT="$out" npm --prefix web run e2e -- --grep '@app-perf' --workers 1 >&2
[[ -s $out ]] || fail "the @app-perf test wrote nothing to $out"
jq -e '(.home_ready_ms | .n == 20 and (.p50 | type == "number") and (.p95 | type == "number"))
    and (.ssh_open_ms | .n == 20 and (.p50 | type == "number") and (.p95 | type == "number"))
    and .samples == 40' "$out" >/dev/null || fail "unexpected JSON: $(cat "$out")"
cat "$out"
