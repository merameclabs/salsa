#!/usr/bin/env bash
# Gate 46: the live view's performance in Chromium. Runs the
# @live-view-perf Playwright test alone, on one worker, with every CPU kept awake (the view decodes
# on the page's main thread, and a vCPU that just woke runs slower: tools/keep-awake), and prints its
# JSON: {"first_picture_ms": {"n", "p50", "p95"}, "fps"}. Playwright's own output goes to stderr.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
out="$GATE_TMP/live-view-perf.json"
rm -f "$out"
python3 "$REPO_ROOT/tools/keep-awake" 600 >"$GATE_TMP/live-view-awake.out" 2>&1 &
awake=$!
trap 'kill -TERM "$awake" 2>/dev/null || true; wait "$awake" 2>/dev/null || true' EXIT
for _ in $(seq 100); do
  [[ $(head -n 1 "$GATE_TMP/live-view-awake.out" 2>/dev/null) == "awake "* ]] && break
  sleep 0.1
done
SALSA_LIVE_PERF_OUT="$out" npm --prefix web run e2e -- --grep '@live-view-perf' --workers 1 >&2
[[ -s $out ]] || fail "the @live-view-perf test wrote nothing to $out"
jq -e '(.first_picture_ms | (.n | type == "number") and (.p50 | type == "number") and (.p95 | type == "number"))
    and (.fps | type == "number")' "$out" >/dev/null || fail "unexpected JSON: $(cat "$out")"
cat "$out"
