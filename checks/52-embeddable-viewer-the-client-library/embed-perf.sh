#!/usr/bin/env bash
# Gate 52: an embedded session's first picture, from connect (`measure embed`). Runs the
# @embed-perf Playwright test alone, on one worker, with every CPU kept awake (tools/keep-awake),
# as gate 51's t4-perf.sh does, checks its JSON's shape (20 connects of each element) and prints
# it. Playwright's own output goes to stderr.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
out="$GATE_TMP/embed-perf.json"
rm -f "$out"
awake="$GATE_TMP/embed-perf.awake"
python3 "$REPO_ROOT/tools/keep-awake" 600 >"$awake" 2>&1 &
awake_pid=$!
trap 'kill "$awake_pid" 2>/dev/null || true; wait "$awake_pid" 2>/dev/null || true' EXIT
for ((i = 0; i < 100; i++)); do # up to 10 s
  [[ $(head -n 1 "$awake" 2>/dev/null) == "awake "* ]] && break
  sleep 0.1
done
[[ $(head -n 1 "$awake" 2>/dev/null) == "awake "* ]] ||
  fail "tools/keep-awake didn't start its loops: $(head -c 300 "$awake")"
SALSA_EMBED_PERF_OUT="$out" npm --prefix web run e2e -- --grep '@embed-perf' --workers 1 >&2
[[ -s $out ]] || fail "the @embed-perf test wrote nothing to $out"
jq -e '(.ssh_ready_ms | .n == 20 and (.p50 | type == "number") and (.p95 | type == "number"))
    and (.vnc_ready_ms | .n == 20 and (.p50 | type == "number") and (.p95 | type == "number"))
    and .samples == 40' "$out" >/dev/null || fail "unexpected JSON: $(cat "$out")"
cat "$out"
