#!/usr/bin/env bash
# The ack floor on FreeRDP's shadow server, black-box (ack-floor.py says what it shows): an
# agent's rdp desktop that no one watches is paced at about two of its host's frames a second under
# a 20 Hz animation, a call of the agent's gets every frame, an act beside the animation settles,
# and an observe under the floor shows the X screen as it is.
set -euo pipefail
source "$REPO_ROOT/checks/43-settling-steps-and-staleness-on/lib.sh"
trap cleanup43 EXIT

rdp_start R
desk_env "$(rdp_toml dev-rdp "$R_PORT" "$R_CERT" dev-rdp-pw "$R_USER")"
secret dev-rdp-pw dev-rdp "$R_PASSWORD"
SALSA_URL=$SALSA_URL SALSA_BIN=$SALSA_BIN python3 -I "$REPO_ROOT/checks/desktop/ack-floor.py" \
  --state "$SALSA_STATE" --target dev-rdp --display "$R_DISPLAY" 2>"$W/ack-floor.err" ||
  fail "the ack floor: $(tail -c 2500 "$W/ack-floor.err")"
