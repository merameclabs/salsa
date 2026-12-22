#!/usr/bin/env bash
# Gate 43: settle's modes on the scene desktop, through
# agent43.py's `modes` scenario: the open's settle (until quiet, no events, no active regions); an
# act's default (change_then_quiet); `until: change` on the spinner's first frames; `quiet` with
# `min_ms`; a timeout with nothing changing (settled=false, changed=false); `ignore` for an animation
# the act starts; `observe` with `settle` waiting for a change made without the agent, and its
# unsolicited_change; `active_regions` over a video, and clear 3 s after it stops; settle's
# validation (nothing runs); REST's act and observe with settle.
set -euo pipefail
source "$REPO_ROOT/checks/43-settling-steps-and-staleness-on/lib.sh"
trap cleanup43 EXIT

scene_start S
desk_env "$(fake_toml scenes "$S_PORT")"
scenario43 modes --target scenes --log "$S_LOG" --control "$S_FIFO"
