#!/usr/bin/env bash
# measure s8: `step` under parallel calls, over the TS SDK's parallel
# scenario (4 lanes x 25 rounds of observe, then an act sent twice at once), and the median image
# tokens per turn, over real Claude Code's tokens loop (25 turns on the 1280x800 desktop), counted
# in the scripted model's log, where the model receives them. Its stdout is s8.py measure's one
# JSON object (also written to $S8_RUN_DIR/measure.json when that is set); the rest goes to stderr.
set -euo pipefail
# Outside the gate (run by hand), the repository is the one this script is in.
export REPO_ROOT=${REPO_ROOT:-$(git -C "$(dirname "$0")" rev-parse --show-toplevel)}
source "$REPO_ROOT/checks/50-m3-agent-host-matrix-and/lib.sh"
trap cleanup50 EXIT
{
  s8_env
  hosts_install
  mark=$(fake_mark "$S8_EVENTS")
  mkdir -p "$W/parallel.cues"
  node "$TS_HOST" parallel --salsa "$SALSA_BIN" --state "$SALSA_STATE" --tap "$W/parallel.tap.jsonl" \
    --tap-py "$C50/tap.py" \
    --cues "$W/parallel.cues" >"$W/parallel.out" 2>"$W/parallel.err" </dev/null ||
    fail "the TS SDK's parallel scenario exited $?: $(tail -c 800 "$W/parallel.err")"
  claude_run tokens tokens
  [[ $RC == 0 ]] || fail "Claude Code's tokens loop exited $RC: $(tail -c 800 "$W/tokens.err")"
} >&2
s8py measure --dir "$W" --ts parallel --claude tokens --s8 "$S8_EVENTS" --from "$mark" >"$W/measure.json"
if [[ -n ${S8_RUN_DIR:-} ]]; then
  mkdir -p "$S8_RUN_DIR"
  cp "$W/measure.json" "$S8_RUN_DIR/measure.json"
fi
cat "$W/measure.json"
