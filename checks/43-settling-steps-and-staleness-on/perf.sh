#!/usr/bin/env bash
# Gate 43's measure, with release builds and salsa serve --dev, on the scene
# desktop at 1024 x 768 (the image is the screen):
# - overhead_ms: 30 acts, each a click on the flash trigger with the default settle (after a reset);
#   a sample is the answer's arrival less (the flash's last change + 300 ms), both on the monotonic
#   clock (the scene server logs time.monotonic()); T9's "settle + 100 ms";
# - first_act_ms: 30 pairs of an observe and then a click on the background with return none: the
#   click's call time, which holds the drain and the tile check on a still screen.
# Every CPU is kept awake (tools/keep-awake): the settle sleeps 300 ms before the observation's
# work, which a just-woken vCPU slows. One JSON object on stdout.
set -euo pipefail
source "$REPO_ROOT/checks/43-settling-steps-and-staleness-on/lib.sh"
trap cleanup43 EXIT

{
  scene_start S
  desk_env "$(fake_toml scenes "$S_PORT")"
  keep_awake
} >&2
a43 bench --target scenes --log "$S_LOG" --control "$S_FIFO" --count 30 >"$W/bench.json" 2>"$W/bench.err" ||
  fail "agent43.py bench: $(tail -c 1500 "$W/bench.err")"
cat "$W/bench.json"
