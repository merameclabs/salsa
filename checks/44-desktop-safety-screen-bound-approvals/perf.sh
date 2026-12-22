#!/usr/bin/env bash
# Gate 44's measure, with release builds and salsa serve --dev, on the scene
# desktop tagged prod at 1024 x 768:
# - held_ms: 30 clicks, each after an observe, held by the built-in policy: the approval_required
#   call's time (the decision, the approval's screen, a 1024 x 768 PNG, and the approval);
# - confirmed_ms: each confirmed through the dev page and made again (return none): the call's time,
#   with gate 43's stale check and this gate's step and screen checks on a still screen;
# - export_ms: `salsa recording export --format trajectory --images DIR` of the bench's own recording,
#   the median of 3 runs.
# Every CPU is kept awake (tools/keep-awake): the calls come between short idle gaps, which a
# just-woken vCPU slows. One JSON object on stdout.
set -euo pipefail
source "$REPO_ROOT/checks/44-desktop-safety-screen-bound-approvals/lib.sh"
trap cleanup43 EXIT

{
  scene_start S
  desk_env "$(fake_toml scenes-prod "$S_PORT" prod)"
  keep_awake
  mkdir -p "$W/traj"
} >&2
a44 bench --prod scenes-prod --log "$S_LOG" --control "$S_FIFO" --dir "$W/traj" --count 30 \
  >"$W/bench.json" 2>"$W/bench.err" || fail "agent44.py bench: $(tail -c 1500 "$W/bench.err")"
cat "$W/bench.json"
