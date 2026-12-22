#!/usr/bin/env bash
# Gate 43: the settle corpus on the scene desktop, through
# agent43.py's `corpus` scenario. Ten runs each of the spinner, the toast, the flash with a video
# playing and the flash with a blinking caret, each an act on the scene's trigger with
# `settle: {timeout_ms: 5000}`: zero false settles (no `settled: true` with a picture other than the
# scene's final one, or before its last change + 300 ms), each settled within its last change +
# 2.3 s, at least 8 clean runs a scene (a run in which the scene server itself went 250 ms without a
# change is void: the source was still, so a settle there isn't false). The spinner's answers come
# after its 1.5 s, which the quiet wait's 1 s cap couldn't wait for: the shortcut is gone. Then the
# endless scene, 3 times: settled=false and changed=true at the 2 s timeout.
set -euo pipefail
source "$REPO_ROOT/checks/43-settling-steps-and-staleness-on/lib.sh"
trap cleanup43 EXIT

scene_start S
desk_env "$(fake_toml scenes "$S_PORT")"
scenario43 corpus --target scenes --log "$S_LOG" --control "$S_FIFO"
