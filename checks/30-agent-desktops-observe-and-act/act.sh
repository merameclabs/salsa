#!/usr/bin/env bash
# Gate 30: act on the fake desktop (1920 x 1080), checked against its input log, through desk.py's
# `act` and `once` scenarios.
# - act: the three spaces' maps; click, a right double click, down/up, drag with its dwell, scroll;
#   chords, key names, a held shift released at the act's end; typed text as keysyms (method_used
#   keysym); wait; return's screenshot (the click's mark at the clicked pixel), crop's rectangle and
#   none; ten bad acts refused, each running nothing; each lane's S.
# - once: a repeat within 2 s and a call_id's repeat after 3 s replay; another step runs; a
#   replay's screenshot is taken anew; two lanes' acts run one after the other while observe
#   answers at once.
set -euo pipefail
source "$REPO_ROOT/checks/30-agent-desktops-observe-and-act/lib.sh"
trap cleanup30 EXIT

fake_start F
desk_env "$(fake_toml fake "$F_PORT")"
scenario act --fake fake --events "$F_EVENTS" --size 1920x1080
scenario once --fake fake --events "$F_EVENTS" --size 1920x1080
