#!/usr/bin/env bash
# Gate 30's measure, with release builds and salsa serve --dev:
# - open_vnc_ms, open_rdp_ms: 10 session_opens each on an x11vnc testenv and a shadow-server testenv
#   (1024 x 768), each a new session closed after it, from the request to the answer (which holds
#   the first quiet observation);
# - observe_ms: 50 observes of the fake desktop at 1920 x 1080, scaled to 1365 x 768, on one
#   kept-alive connection;
# - act_ms: 50 clicks with return none, each with its own call_id.
# Each request's DPoP headers are made before its clock starts. One JSON object on stdout.
set -euo pipefail
source "$REPO_ROOT/checks/30-agent-desktops-observe-and-act/lib.sh"
trap cleanup30 EXIT

{
  fake_start F
  vnc_start V
  rdp_start R
  desk_env "$(
    fake_toml fake "$F_PORT"
    vnc_toml dev-vnc "$V_PORT"
    rdp_toml dev-rdp "$R_PORT" "$R_CERT" dev-rdp-pw "$R_USER"
  )"
  secret dev-rdp-pw dev-rdp "$R_PASSWORD"
} >&2
dj ov bench open --target dev-vnc --count 10
dj or bench open --target dev-rdp --count 10
dj ob bench observe --target fake --count 50
dj ac bench act --target fake --count 50
jq -n --slurpfile ov "$W/ov.json" --slurpfile or "$W/or.json" --slurpfile ob "$W/ob.json" --slurpfile ac "$W/ac.json" \
  '{open_vnc_ms: $ov[0].open_ms, open_rdp_ms: $or[0].open_ms, observe_ms: $ob[0].observe_ms, act_ms: $ac[0].act_ms}'
