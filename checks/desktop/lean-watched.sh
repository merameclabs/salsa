#!/usr/bin/env bash
# A lean session watched, black-box, on gate 33's helpers (with gate 35's `ready` over them),
# `salsa-dev probe desktop --egress passthrough` as the opener and `salsa-dev probe watch --join` as
# the joiner. Two lean targets on one server: R, the patched shadow server, which resets in-channel
# (--gfx-reset), and S, the stock one; R probed with --epoch, which stores that its host resets, and
# S first never probed, then probed (it stores no in-channel reset).
# - R, before a joiner: lean, promotable, no salsa frame or salsa encode.
# - R, a joiner: it gets video; meanwhile the dev stats say class full (promotion full, one forced
#   Epoch, the opener still on passthrough, the joiner on V) and salsa serve has the session's salsa
#   frame and salsa encode.
# - R, the joiner gone: after the hold-down (10 s) the display processes stop, with no Epoch (the
#   count unchanged): class lean again, one demotion. The opener's stream never stopped: its probe
#   ends cleanly, its composite the X screen.
# - S, never probed: a join is refused lean_session, with a message that says why (no probe asked
#   its host for an Epoch); no display process starts.
# - S, probed: a joiner promotes it at an ARC reconnect (class full, epochs reconnect, one
#   reconnect, the opener still on passthrough) and gets video.
set -euo pipefail
source "$REPO_ROOT/checks/35-egress-transitions-and-epochs/lib.sh"
trap cleanup35 EXIT

rdp_start R --gfx-reset
rdp_start S
{
  rdp_lean_toml dev-rdp-r "$R_PORT" "$R_CERT" r-pw "$R_USER"
  rdp_lean_toml dev-rdp-s "$S_PORT" "$S_CERT" s-pw "$S_USER"
} >"$W/lean.toml"
salsa_start --config "$W/lean.toml"
secret r-pw dev-rdp-r "$R_PASSWORD"
secret s-pw dev-rdp-s "$S_PASSWORD"
ready dev-rdp-r 'epoch as text: reset in-channel'

watcher() { # NAME SESSION SCRIPT [ARGS...]: a joiner, its report in $W/NAME.json
  local name=$1 sid=$2 script=$3
  shift 3
  "$DEV" probe watch --url "$SALSA_SWP" --insecure --join "$sid" --script "$script" --out "$W/$name" \
    "$@" >"$W/$name.json" 2>"$W/$name.err" </dev/null
}

# --- R: lean, then promoted for a joiner -----------------------------------------------------------------
pt_hold L dev-rdp-r 20000
lean() {
  stats_at l0 "$L_SID" && jq_at "$W/l0.json" '.video.class == "lean" and .video.promotion.state == "lean"
    and .video.promotion.promotable == true and .video.frame == null and .video.viewers.passthrough == 1'
}
wait_for 5 lean || fail "R before a joiner: $(jq -c '.video | {class, promotion, viewers}' "$W/l0.json")"
no_display "$L_SID" || fail "lean session $L_SID has a display process before a joiner"
printf '%s\n' '{"wait_video": 1, "timeout_ms": 8000}' '{"sleep_ms": 2000}' '{"close": true}' >"$W/join.script"
watcher J "$L_SID" "$W/join.script" &
J_PID=$!
promoted() {
  stats_at l1 "$L_SID" && jq_at "$W/l1.json" '.video.class == "full" and .video.promotion.state == "full"
    and .video.promotion.promotions == 1 and .video.epochs.forced == 1
    and .video.viewers.passthrough == 1 and .video.viewers.v == 1 and .video.frame != null'
}
wait_for 8 promoted || fail "R with a joiner: $(jq -c '.video | {class, promotion, viewers, epochs: .epochs.forced}' "$W/l1.json")"
display_pids L
wait "$J_PID" || fail "the joiner got no video: $(tail -c 600 "$W/J.err")"
jq_at "$W/J.json" '.ok == true' || fail "J: $(head -c 600 "$W/J.json")"
count=$(jq -r '.video.epochs.count' "$W/l1.json")

# --- R: the joiner gone, the hold-down, the demotion ----------------------------------------------------
demoted() {
  stats_at l2 "$L_SID" && jq -e --argjson n "$count" '.video.class == "lean"
    and .video.promotion.state == "lean" and .video.promotion.demotions == 1 and .video.frame == null
    and .video.viewers.v == 0 and .video.epochs.count == $n' "$W/l2.json" >/dev/null
}
wait_for 15 demoted || fail "R after the joiner left: $(jq -c '.video | {class, promotion, viewers, epochs: .epochs.count}' "$W/l2.json")"
wait_for 5 no_display "$L_SID" || fail "lean session $L_SID kept a display process after its demotion"
probe_done L 30 || fail "the opener's probe didn't end"
jq_at "$W/L.json" '.error == null and .egress == "passthrough" and .closed == "client_closed"' ||
  fail "L: $(head -c 800 "$W/L.json")"
screen_is R L

# --- S, never probed: no one asked its host for an Epoch: refused, saying why --------------------------
pt_hold M dev-rdp-s 6000
watcher K "$M_SID" "$W/join.script" --expect-error lean_session ||
  fail "S's join wasn't refused lean_session: $(head -c 600 "$W/K.json") $(tail -c 300 "$W/K.err")"
jq_at "$W/K.json" '.error == "lean_session" and (.message | test("salsa rdp probe --epoch"))' ||
  fail "S's refusal doesn't say why: $(cat "$W/K.json")"
no_display "$M_SID" || fail "lean session $M_SID started a display process for a refused joiner"
probe_done M 20 || fail "S's opener didn't end"

# --- S, probed: no in-channel reset, so the joiner promotes it at an ARC reconnect ----------------------
ready dev-rdp-s 'epoch as text: no in-channel reset'
pt_hold N dev-rdp-s 15000
s_lean() {
  stats_at n0 "$N_SID" && jq_at "$W/n0.json" '.video.class == "lean" and .video.promotion.promotable == true'
}
wait_for 5 s_lean || fail "S probed, before a joiner: $(jq -c '.video | {class, promotion}' "$W/n0.json")"
watcher G "$N_SID" "$W/join.script" &
G_PID=$!
arc_promoted() {
  stats_at n1 "$N_SID" && jq_at "$W/n1.json" '.video.class == "full" and .video.promotion.promotions == 1
    and .video.epochs.mode == "reconnect" and .video.epochs.forced == 1 and .gfx.reconnects == 1
    and .video.viewers.passthrough == 1 and .video.viewers.v == 1 and .video.frame != null'
}
wait_for 15 arc_promoted ||
  fail "S probed, with a joiner: $(jq -c '{video: (.video | {class, promotion, viewers, epochs}), reconnects: .gfx.reconnects}' "$W/n1.json")"
wait "$G_PID" || fail "S's joiner got no video: $(tail -c 600 "$W/G.err")"
jq_at "$W/G.json" '.ok == true' || fail "G: $(head -c 600 "$W/G.json")"
probe_done N 30 || fail "S's opener didn't end after the reconnect"
jq_at "$W/N.json" '.error == null and .egress == "passthrough" and .closed == "client_closed"' ||
  fail "N: $(head -c 800 "$W/N.json")"
echo "ok: a lean session promoted for a joiner (in-channel and by ARC), demoted after it left, and refused where no probe asked its host for an Epoch"
