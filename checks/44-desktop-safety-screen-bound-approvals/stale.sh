#!/usr/bin/env bash
# Gate 44, through agent44.py's `stale` scenario, on the scene desktop:
# a confirmed click whose target changed is stale_observation with the screen message,
# sends nothing, leaves its approval stale, and policy.decided says stale; the same call again is
# held anew, with the new screen; a change elsewhere doesn't void it; another act in the lane, or a
# newer screen seen in it, voids it with the step message; keys alone are voided by a change anywhere
# but not by a blinking caret; on prod, gate 43's stale check refuses an armed lane's confirmed act
# first, and its approval is stale too; a new screen size voids it.
set -euo pipefail
source "$REPO_ROOT/checks/44-desktop-safety-screen-bound-approvals/lib.sh"
trap cleanup43 EXIT

scenes_env
scenario44 stale --target scenes --prod scenes-prod --log "$S_LOG" --control "$S_FIFO"
