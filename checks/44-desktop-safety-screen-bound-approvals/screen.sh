#!/usr/bin/env bash
# Gate 44, through agent44.py's `screen` scenario, on the scene
# desktop tagged prod: a held click's approval item has its screen (the open's step, 1024 x 768, its
# target, binds targets) and no safety checks, and is in the pending list; the screen route is the
# PNG byte for byte (image/png, no-store), the desktop's picture exactly; nothing reached the
# desktop; confirmed, the same call clicks once, the approval is used, and its screen is gone; a
# drag lists both points; keys alone bind the screen; a click on a playing video binds the screen and
# runs while the video plays; an unknown approval's screen is not_found.
set -euo pipefail
source "$REPO_ROOT/checks/44-desktop-safety-screen-bound-approvals/lib.sh"
trap cleanup43 EXIT

scenes_env
scenario44 screen --prod scenes-prod --log "$S_LOG" --control "$S_FIFO"
