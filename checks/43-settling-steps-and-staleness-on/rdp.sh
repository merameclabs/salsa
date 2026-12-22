#!/usr/bin/env bash
# Gate 43 on FreeRDP's shadow server, through agent43.py's `rdp`
# scenario: an act that types a command printing 20 lines over 1 s answers settled=true, and its
# image is the X screen once that is still (xwd), or, when the desktop itself sent no frame for the
# settle's quiet mid-burst (a loaded machine: Xvfb, the xterm and the shadow server wait for a CPU),
# the picture before that pause, which the session's recording shows (`salsa-dev rec frames`,
# read after the close); a dialog that appears on its own (xmessage) makes
# the next click on it stale_observation, whose image is the X screen with the dialog, and the
# dialog stays.
set -euo pipefail
source "$REPO_ROOT/checks/43-settling-steps-and-staleness-on/lib.sh"
trap cleanup43 EXIT

rdp_start R
desk_env "$(rdp_toml dev-rdp "$R_PORT" "$R_CERT" dev-rdp-pw "$R_USER")"
secret dev-rdp-pw dev-rdp "$R_PASSWORD"
scenario43 rdp --target dev-rdp --display "$R_DISPLAY"
