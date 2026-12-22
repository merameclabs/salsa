#!/usr/bin/env bash
# Gate 35: D6, black-box: a visible passthrough primary's acks don't wait for salsa frame while it
# trails by less than a second. Past its second, on a host never asked for an Epoch, they wait for
# it again; on one that makes them, salsa frame is detached instead, and a new one starts at the
# next forced Epoch. A full server with two Planar testenvs playing ffplay's testsrc2: A, the stock
# shadow server, never probed (a probe would store that it doesn't reset in-channel, and its forced
# Epochs would be ARC reconnects), and R, the patched one, which resets in-channel and whose probe
# stores that; a passthrough probe of each. salsa frame is stopped with SIGSTOP and let go with
# SIGCONT. The dev stats' hub fields are those of the moment a request reaches the hub, even while
# its answer waits a second for the stopped process, so the requests start in the background at the
# moments measured.
# - A, keeping up: pacing primary, frame_lag_ms under 1000.
# - A, a 600 ms stop: 500 ms into it, pacing is still primary, and the acks ran at least 5 frames
#   ahead of salsa frame's Done.
# - A, a 3 s stop: 1.8 s and 2.6 s into it, pacing both and frame_lag_ms at least 1000, and the acks
#   grew by at most one frame between the two.
# - A, let go: pacing primary again within 5 s, and the acks grow.
# - A, with the video stopped, the probe's composite equals the X screen.
# - R, a stop: 1.8 s and 2.6 s into it, salsa frame was detached once (no restart counted), the
#   pacing is primary, and the acks grew by at least 5 frames between the two; the session's salsa
#   frame is a new process.
# - R, within 5 s of the stop: re-attached at a forced Epoch (restart state none, one forced Epoch),
#   pacing primary within its second, and the acks grow; with the video stopped, the probe's
#   composite equals the X screen, and the probe ended as it should.
set -euo pipefail
source "$REPO_ROOT/checks/35-egress-transitions-and-epochs/lib.sh"
trap 'kill -CONT "${P_FRAME:-0}" "${Q_FRAME:-0}" 2>/dev/null || true; cleanup35' EXIT

rdp_start A
rdp_start R --gfx-reset
{
  rdp_toml dev-rdp "$A_PORT" "$A_CERT" rdp-pw "$A_USER"
  rdp_toml dev-rdp-r "$R_PORT" "$R_CERT" r-pw "$R_USER"
} >"$W/full.toml"
salsa_start --config "$W/full.toml"
secret rdp-pw dev-rdp "$A_PASSWORD"
secret r-pw dev-rdp-r "$R_PASSWORD"
ready dev-rdp-r 'epoch as text: reset in-channel'
video_on A
pt_hold P dev-rdp 22000
display_pids P
lag_json() { jq -c '{pacing: .video.pacing, acked: .video.acked, frame_done: .video.frame_done, lag: .video.frame_lag_ms}' "$1"; }
keeping_up() {
  stats_at k0 "$P_SID" &&
    jq_at "$W/k0.json" '.video.pacing == "primary" and (.video.frame_lag_ms | type == "number" and . < 1000)
      and (.video.acked | type == "number") and (.video.frame_done | type == "number")'
}
wait_for 5 keeping_up || fail "before any stop: $(lag_json "$W/k0.json")"

# --- A 600 ms stop: the acks run ahead -------------------------------------------------------------------
kill -STOP "$P_FRAME"
sleep 0.5
stats_later s1 "$P_SID"
sleep 0.1
kill -CONT "$P_FRAME"
stats_wait
jq_at "$W/s1.json" '.video.pacing == "primary" and (.video.acked - .video.frame_done >= 5)' ||
  fail "500 ms into a stop of salsa frame, the acks didn't run ahead of it: $(lag_json "$W/s1.json")"
wait_for 5 keeping_up || fail "after the 600 ms stop, salsa frame didn't catch up: $(lag_json "$W/k0.json")"

# --- A 3 s stop: past a second, salsa frame paces again -------------------------------------------------
kill -STOP "$P_FRAME"
sleep 1.8
stats_later s2 "$P_SID"
sleep 0.8
stats_later s3 "$P_SID"
sleep 0.4
kill -CONT "$P_FRAME"
stats_wait
for s in s2 s3; do
  jq_at "$W/$s.json" '.video.pacing == "both" and .video.frame_lag_ms >= 1000' ||
    fail "$s, over a second into a stop of salsa frame: $(lag_json "$W/$s.json")"
done
a2=$(jq '.video.acked' "$W/s2.json") a3=$(jq '.video.acked' "$W/s3.json")
((a3 - a2 <= 1)) || fail "the acks grew from $a2 to $a3 while salsa frame was over a second behind"

# --- Let go -----------------------------------------------------------------------------------------------
wait_for 5 keeping_up || fail "after the 3 s stop, salsa frame didn't catch up: $(lag_json "$W/k0.json")"
a4=$(jq '.video.acked' "$W/k0.json")
sleep 1
stats_at s5 "$P_SID"
a5=$(jq '.video.acked' "$W/s5.json")
((a5 > a4)) || fail "the acks didn't grow after salsa frame caught up ($a4 -> $a5)"
video_off
probe_done P 40 || fail "probe P didn't end"
jq_at "$W/P.json" '.error == null and .egresses == ["passthrough"] and .closed == "client_closed"' ||
  fail "P: $(head -c 1000 "$W/P.json")"
screen_is A P

# --- R: past its second, salsa frame is detached and comes back at an Epoch -----------------------------
video_on R
pt_hold Q dev-rdp-r 22000
display_pids Q
detach_json() { jq -c '{pacing: .video.pacing, acked: .video.acked, lag: .video.frame_lag_ms, restart: .video.restart,
  forced: .video.epochs.forced}' "$1"; }
r_keeping_up() {
  stats_at r0 "$Q_SID" &&
    jq_at "$W/r0.json" '.video.pacing == "primary" and (.video.frame_lag_ms | type == "number" and . < 1000)
      and .video.restart.detaches == 0 and .video.epochs.forced == 0'
}
wait_for 5 r_keeping_up || fail "R, before any stop: $(detach_json "$W/r0.json")"
stopped=$Q_FRAME
kill -STOP "$stopped"
sleep 1.8
stats_later d2 "$Q_SID"
sleep 0.8
stats_later d3 "$Q_SID"
stats_wait
kill -CONT "$stopped" 2>/dev/null || true
for s in d2 d3; do
  jq_at "$W/$s.json" '.video.pacing == "primary" and .video.restart.detaches == 1 and .video.restart.restarts == 0' ||
    fail "R, $s, over a second into a stop of salsa frame: $(detach_json "$W/$s.json")"
done
a2=$(jq '.video.acked' "$W/d2.json") a3=$(jq '.video.acked' "$W/d3.json")
((a3 - a2 >= 5)) || fail "R: the acks grew only from $a2 to $a3 while salsa frame was detached"
display_pids Q
[[ $Q_FRAME != "$stopped" ]] || fail "R: the stopped salsa frame ($stopped) is still the session's"
reattached() {
  stats_at r1 "$Q_SID" &&
    jq_at "$W/r1.json" '.video.restart.state == "none" and .video.restart.detached == false
      and .video.restart.detaches == 1 and .video.epochs.forced == 1 and .video.pacing == "primary"
      and (.video.frame_lag_ms | type == "number" and . < 1000)'
}
wait_for 5 reattached || fail "R: salsa frame didn't re-attach at a forced Epoch: $(detach_json "$W/r1.json")"
a4=$(jq '.video.acked' "$W/r1.json")
sleep 1
stats_at r2 "$Q_SID"
a5=$(jq '.video.acked' "$W/r2.json")
((a5 > a4)) || fail "R: the acks didn't grow after the re-attach ($a4 -> $a5)"
video_off
probe_done Q 40 || fail "probe Q didn't end"
jq_at "$W/Q.json" '.error == null and .egresses == ["passthrough"] and .closed == "client_closed"' ||
  fail "Q: $(head -c 1000 "$W/Q.json")"
screen_is R Q
echo ok
