#!/usr/bin/env bash
# Gate 44 on FreeRDP's shadow server, through agent44.py's `rdp`
# scenario: the target is untagged, so a click's hold comes from model_safety; a dialog (xmessage)
# that appears under the held click voids it once confirmed (stale_observation with the
# screen message; its image is the X screen with the dialog, which stays); held again, the approval's
# screen is the X screen (xwd), and confirmed the click runs.
set -euo pipefail
source "$REPO_ROOT/checks/44-desktop-safety-screen-bound-approvals/lib.sh"
trap cleanup43 EXIT

rdp_start R
desk_env "$(rdp_toml dev-rdp "$R_PORT" "$R_CERT" dev-rdp-pw "$R_USER")"
secret dev-rdp-pw dev-rdp "$R_PASSWORD"
scenario44 rdp --target dev-rdp --display "$R_DISPLAY"
