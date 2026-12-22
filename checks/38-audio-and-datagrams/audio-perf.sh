#!/usr/bin/env bash
# Gate 38: the sound's latency, underruns, bitrate and the adapter's CPU in Chromium (`measure
# audio`). Runs the @audio-perf Playwright test alone, on one worker, with every CPU kept awake
# (tools/keep-awake: the adapter wakes 20 times a second, README §11), and prints its JSON.
# Playwright's own output goes to stderr.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
out="$GATE_TMP/audio-perf.json"
rm -f "$out"
awake="$GATE_TMP/audio-perf.awake"
python3 "$REPO_ROOT/tools/keep-awake" 600 >"$awake" 2>&1 &
awake_pid=$!
trap 'kill "$awake_pid" 2>/dev/null || true; wait "$awake_pid" 2>/dev/null || true' EXIT
for ((i = 0; i < 100; i++)); do # up to 10 s
  [[ $(head -n 1 "$awake" 2>/dev/null) == "awake "* ]] && break
  sleep 0.1
done
[[ $(head -n 1 "$awake" 2>/dev/null) == "awake "* ]] ||
  fail "tools/keep-awake didn't start its loops: $(head -c 300 "$awake")"
SALSA_AUDIO_PERF_OUT="$out" npm --prefix web run e2e -- --grep '@audio-perf' --workers 1 >&2
[[ -s $out ]] || fail "the @audio-perf test wrote nothing to $out"
jq -e '(.webtransport | (.latency_ms | .n >= 1 and (.p50 | type == "number") and (.p95 | type == "number"))
      and (.underruns | type == "number") and (.kbps | type == "number"))
    and (.wss.latency_ms | (.n | type == "number") and (.p50 | type == "number"))
    and (.adapter_cpu_pct | type == "number")' "$out" >/dev/null || fail "unexpected JSON: $(cat "$out")"
cat "$out"
