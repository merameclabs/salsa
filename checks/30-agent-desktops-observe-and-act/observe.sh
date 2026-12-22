#!/usr/bin/env bash
# Gate 30: observe on the fake desktop (1920 x 1080), through desk.py's `observe` scenario: a region
# in each space shows exactly the screen rectangle it maps to; a region past its space is
# out_of_bounds; if_changed_since leaves out an unchanged screen and sends a changed one; a PNG over
# max_bytes comes as a JPEG within it (MCP and REST), and an image over it as a JPEG too is left
# out; draw_cursor draws the arrow at the pointer, and only when asked; the cursor is reported in
# image pixels; after session_close, observe is session_expired.
set -euo pipefail
source "$REPO_ROOT/checks/30-agent-desktops-observe-and-act/lib.sh"
trap cleanup30 EXIT

fake_start F
desk_env "$(fake_toml fake "$F_PORT")"
scenario observe --fake fake --events "$F_EVENTS" --size 1920x1080
