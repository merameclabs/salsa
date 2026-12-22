#!/usr/bin/env bash
# A lean launch: a person's rdp desktop opened lean when the frame budget has no room, black-box, on
# gate 33's helpers (with gate 35's `ready` over them). One server with `[budget] desktops = 1` and
# two full rdp targets: F, which takes the place, and R, the patched shadow server, which resets
# in-channel (--gfx-reset; probed with --epoch, which stores that).
# - F, opened over passthrough: full, with its salsa frame and salsa encode, the place taken.
# - R, opened over passthrough meanwhile: it opens lean, not at_capacity: no salsa frame or salsa
#   encode, the dev stats saying it launched lean at_capacity, the place still F's alone.
# - R, a joiner while F holds the place: refused at_capacity, and no display process starts.
# - F gone: the place frees, and a joiner promotes R (it gets video; class full, R's display
#   processes running, the place R's); the opener's stream goes on, its probe ending cleanly.
set -euo pipefail
source "$REPO_ROOT/checks/35-egress-transitions-and-epochs/lib.sh"
trap cleanup35 EXIT

rdp_start F
rdp_start R --gfx-reset
{
  rdp_toml dev-rdp-f "$F_PORT" "$F_CERT" f-pw "$F_USER"
  rdp_toml dev-rdp-r "$R_PORT" "$R_CERT" r-pw "$R_USER"
  printf '[budget]\ndesktops = 1\n'
} >"$W/launch.toml"
salsa_start --config "$W/launch.toml"
secret f-pw dev-rdp-f "$F_PASSWORD"
secret r-pw dev-rdp-r "$R_PASSWORD"
ready dev-rdp-r 'epoch as text: reset in-channel'

used() { # N: the server's frame budget has N desktops in use
  local code
  code=$(curl -sS -k -o "$W/budget.json" -w '%{http_code}' "$SALSA_URL/api/dev/budget") &&
    [[ $code == 200 ]] && jq_at "$W/budget.json" ".desktops.used == $1"
}
watcher() { # NAME SESSION SCRIPT [ARGS...]: a joiner, its report in $W/NAME.json
  local name=$1 sid=$2 script=$3
  shift 3
  "$DEV" probe watch --url "$SALSA_SWP" --insecure --join "$sid" --script "$script" --out "$W/$name" \
    "$@" >"$W/$name.json" 2>"$W/$name.err" </dev/null
}

# --- F takes the only place ---------------------------------------------------------------------------
pt_hold F dev-rdp-f 12000
display_pids F
wait_for 5 used 1 || fail "F holds no place: $(cat "$W/budget.json")"

# --- R opens lean for want of room --------------------------------------------------------------------
pt_hold L dev-rdp-r 30000
launched() {
  stats_at l0 "$L_SID" && jq_at "$W/l0.json" '.video.class == "lean" and .video.promotion.state == "lean"
    and .video.promotion.launched == "at_capacity" and .video.promotion.promotable == true
    and .video.frame == null and .video.viewers.passthrough == 1'
}
wait_for 5 launched || fail "R with no place: $(jq -c '.video | {class, promotion, viewers}' "$W/l0.json")"
no_display "$L_SID" || fail "R, launched lean, has a display process"
used 1 || fail "R took a place: $(cat "$W/budget.json")"

# --- a joiner while the place is F's: at_capacity -----------------------------------------------------
printf '%s\n' '{"wait_video": 1, "timeout_ms": 8000}' '{"sleep_ms": 2000}' '{"close": true}' >"$W/join.script"
watcher K "$L_SID" "$W/join.script" --expect-error at_capacity ||
  fail "R's join with no place wasn't refused at_capacity: $(head -c 600 "$W/K.json") $(tail -c 300 "$W/K.err")"
no_display "$L_SID" || fail "R started a display process for a refused joiner"

# --- F gone: a joiner promotes R ----------------------------------------------------------------------
probe_done F 30 || fail "F's probe didn't end"
wait_for 10 used 0 || fail "F's place wasn't freed: $(cat "$W/budget.json")"
watcher J "$L_SID" "$W/join.script" &
J_PID=$!
promoted() {
  stats_at l1 "$L_SID" && jq_at "$W/l1.json" '.video.class == "full" and .video.promotion.state == "full"
    and .video.promotion.launched == "at_capacity" and .video.promotion.promotions == 1
    and .video.viewers.passthrough == 1 and .video.viewers.v == 1 and .video.frame != null'
}
wait_for 8 promoted || fail "R with a joiner: $(jq -c '.video | {class, promotion, viewers}' "$W/l1.json")"
display_pids L
used 1 || fail "R's promotion took no place: $(cat "$W/budget.json")"
wait "$J_PID" || fail "the joiner got no video: $(tail -c 600 "$W/J.err")"
jq_at "$W/J.json" '.ok == true' || fail "J: $(head -c 600 "$W/J.json")"
probe_done L 30 || fail "the opener's probe didn't end"
jq_at "$W/L.json" '.error == null and .egress == "passthrough" and .closed == "client_closed"' ||
  fail "L: $(head -c 800 "$W/L.json")"
echo "ok: a full rdp desktop opened lean with no place left, refused a joiner at_capacity, and was promoted once the place freed"
