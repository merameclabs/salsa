#!/usr/bin/env bash
# A degraded link: a full primary on a weak link goes to V, and comes back to passthrough once the
# link has been healthy for 30 s, black-box, on gate 35's helpers, with `salsa-dev probe desktop
# --egress passthrough` as the page. R is the patched shadow server, which resets in-channel
# (--gfx-reset), so the session forces its Epochs (its probe stored that).
# - A video on R's screen, and the probe reading at most 300 kbit/s (--link-kbps) for its first
#   LIFT_MS: more than ack shaping can bring the host's stream down to. 3 s of that deficit and the
#   primary goes to V: the dev stats' `video.degraded` counts it, and no primary is left.
# - The link lifts and the video stops: the link is healthy (no queue, the host's calm stream under
#   V's target), and after 30 s of it a forced Epoch brings the probe back to passthrough: its
#   picture came over passthrough, V, then passthrough again. The forced Epoch was asked for at
#   least 30 s after the link sent the primary to V, by the session's own clock (`video.epochs`'
#   times): the probe's first V frame waits behind what the weak link still held, so its own
#   times can't say.
# - Typing reaches the shell, and the probe's composite is the X screen.
set -euo pipefail
source "$REPO_ROOT/checks/35-egress-transitions-and-epochs/lib.sh"
trap cleanup35 EXIT

LIFT_MS=10000
HOLD_MS=90000

rdp_start R --gfx-reset
rdp_toml dev-rdp-r "$R_PORT" "$R_CERT" r-pw "$R_USER" >"$W/full.toml"
salsa_start --config "$W/full.toml"
secret r-pw dev-rdp-r "$R_PASSWORD"
ready dev-rdp-r 'epoch as text: reset in-channel'

video_on R
# The probe types 5 s before its hold ends, through the session: the return is over by then (the
# wait for it below fails otherwise), and the probe's end waits for the hold anyway.
pt_hold D dev-rdp-r "$HOLD_MS" --link-kbps 300 --link-lifts-ms "$LIFT_MS" --video-received \
  --scancodes --type 'echo typed-after-the-weak-link > d.txt' --type-at-ms $((HOLD_MS - 5000))
weak() {
  stats_at d0 "$D_SID" && jq_at "$W/d0.json" '.video.degraded.count == 1 and .video.primary == null
    and .video.viewers.v == 1 and (.video.degraded.since_ms | type == "number")'
}
wait_for 20 weak || fail "the weak link didn't send the primary to V: $(jq -c '.video | {degraded, viewers, primary: (.primary | if . == null then null else {deficit_ms, overdue, sent, received} end)}' "$W/d0.json")"
video_off

back() {
  stats_at d1 "$D_SID" && jq_at "$W/d1.json" '.video.viewers.passthrough == 1 and .video.degraded.count == 1
    and .video.degraded.since_ms == null and .video.epochs.forced == 1 and .video.primary.attached == true'
}
held() {
  jq_at "$W/d1.json" '.video.epochs.last_forced_ms - .video.degraded.last_ms >= 30000'
}
wait_for 70 back || fail "no return to passthrough after the link was healthy: $(jq -c '.video | {degraded, viewers, rate: .rungs.native.rate, epochs: .epochs.forced}' "$W/d1.json")"
held || fail "the return didn't wait for 30 s: $(jq -c '.video | {degraded, epochs}' "$W/d1.json")"
typed R d.txt typed-after-the-weak-link $((HOLD_MS / 1000)) || fail "typing after the return didn't reach the shell"
probe_done D $((HOLD_MS / 1000 + 30)) || fail "probe D didn't end"
jq_at "$W/D.json" '.error == null and .egresses == ["passthrough", "v", "passthrough"]
    and .closed == "client_closed"' ||
  fail "D: $(jq -c '{error, egresses, egress_ms, closed}' "$W/D.json")"
screen_is R D
echo ok
