#!/usr/bin/env bash
# Gate 35: a full primary sent to V returns to passthrough at the next Epoch, through forced Epochs
# and their budget, and a host that doesn't reset keeps it on V (S1's fallback), black-box, with
# `salsa-dev probe desktop` as the passthrough client. A full server with two Planar testenvs: R,
# the patched shadow server, which resets in-channel (--gfx-reset), and S, the stock one.
# - R, away and back: V, then passthrough again at one forced Epoch (pacing primary, capable, the
#   adapter's gfx.resets 1); a drop after the return resumes over passthrough within the replay
#   bound (display_seq counted from the return's Epoch); typing reaches the shell; the composite
#   equals the X screen.
# - R, a fresh resume, and a Lost: V, then passthrough.
# - R, the budget: after a return, a Lost leaves the primary on V, returning, its next forced Epoch
#   600 s after the first.
# - R, an opener that asked for V: never passthrough, nothing forced.
# - S, before its probe: no readiness data stored for it (forced Epochs are per target, from each
#   host's stored readiness data), so the hub never asks it (mode off, capable null, no
#   re-advertise); the primary stays on V, and typing still reaches the shell. A host that refuses a
#   forced Epoch it was asked for is a_refused_epoch_leaves_the_primary_on_v's.
# - S, probed: it found no in-channel reset, so a forced Epoch reconnects by ARC
#   (mode reconnect, one reconnect, no re-advertise) and the primary is back on passthrough; typing
#   reaches the shell.
set -euo pipefail
source "$REPO_ROOT/checks/35-egress-transitions-and-epochs/lib.sh"
trap cleanup35 EXIT

rdp_start R --gfx-reset
rdp_start S
# Forced Epochs are off by default: R's probe, which finds that it resets in-channel, turns them on
# for R's sessions.
{
  rdp_toml dev-rdp-r "$R_PORT" "$R_CERT" r-pw "$R_USER"
  rdp_toml dev-rdp-s "$S_PORT" "$S_CERT" s-pw "$S_USER"
} >"$W/full.toml"
salsa_start --config "$W/full.toml"
secret r-pw dev-rdp-r "$R_PASSWORD"
secret s-pw dev-rdp-s "$S_PASSWORD"
ready dev-rdp-r 'epoch as text: reset in-channel'
BACK='["passthrough", "v", "passthrough"]'

# --- R: away and back, then a drop ------------------------------------------------------------------------
# The probe types at 10 s, through the session: after the return, and after the drop's resume.
pt_hold A dev-rdp-r 12000 --away-at-ms 1000 --show-at-ms 3000 --drop-at-ms 6000 \
  --scancodes --type 'echo typed-after-the-return > a.txt' --type-at-ms 10000
away() { stats_at a0 "$A_SID" && jq_at "$W/a0.json" '.video.primary.lapsed == true and .video.epochs.forced == 0'; }
wait_for 4 away || fail "R, away: the primary didn't lapse: $(epochs_json "$W/a0.json")"
returned() {
  stats_at a1 "$A_SID" &&
    jq_at "$W/a1.json" '.video.primary.attached == true and .video.primary.lapsed == false
      and .video.pacing == "primary" and .video.epochs.forced == 1 and .video.epochs.capable == true
      and .video.epochs.returning == false and .gfx.resets == 1'
}
wait_for 7 returned || fail "R, back: no return to passthrough at a forced Epoch: $(epochs_json "$W/a1.json")"
resumed() { stats_at a2 "$A_SID" && jq_at "$W/a2.json" '.video.primary.resumes == 1 and .video.primary.attached == true'; }
wait_for 6 resumed || fail "R, the drop after the return didn't resume over passthrough: $(epochs_json "$W/a2.json")"
typed R a.txt typed-after-the-return 9 || fail "R: typing after the return didn't reach the shell"
probe_done A 30 || fail "probe A didn't end"
jq_at "$W/A.json" ".error == null and .egresses == $BACK and .epochs == 3 and .closed == \"client_closed\"
    and .resumed.egress == \"passthrough\" and (.resumed.display_seq | type == \"number\")" ||
  fail "A: $(head -c 1200 "$W/A.json")"
screen_is R A

# --- R: a fresh resume, and a Lost ------------------------------------------------------------------------
pt_hold F dev-rdp-r 7000 --drop-at-ms 1000 --drop-fresh
probe_done F 30 || fail "probe F didn't end"
jq_at "$W/F.json" ".error == null and .resumed.egress == \"v\" and .egresses == $BACK" ||
  fail "F (a fresh resume): $(head -c 1000 "$W/F.json")"
pt_hold L dev-rdp-r 7000 --lost-at-ms 1000
probe_done L 30 || fail "probe L didn't end"
jq_at "$W/L.json" ".error == null and .egresses == $BACK" || fail "L (Lost): $(head -c 1000 "$W/L.json")"

# --- R: the budget ----------------------------------------------------------------------------------------
pt_hold B dev-rdp-r 10000 --away-at-ms 1000 --show-at-ms 2500 --lost-at-ms 5500
held() {
  stats_at b0 "$B_SID" &&
    jq_at "$W/b0.json" '.video.primary == null and .video.epochs.forced == 1 and .video.epochs.returning == true
      and .video.epochs.capable == true and (.video.epochs.last_forced_ms | type == "number")
      and .video.epochs.next_forced_ms == .video.epochs.last_forced_ms + 600000'
}
sleep 6
wait_for 3 held || fail "B: after one return and a Lost, the budget didn't hold the primary on V: $(epochs_json "$W/b0.json")"
probe_done B 30 || fail "probe B didn't end"
jq_at "$W/B.json" '.error == null and .egresses == ["passthrough", "v", "passthrough", "v"]' ||
  fail "B (the budget): $(head -c 1000 "$W/B.json")"

# --- R: an opener that asked for V never returns ----------------------------------------------------------
hold_desktop V dev-rdp-r 6000 --egress v --away-at-ms 1000 --show-at-ms 2500
sleep 4
stats_at v0 "$V_SID"
jq_at "$W/v0.json" '.video.epochs.forced == 0 and .video.epochs.returning == false and .video.primary == null' ||
  fail "V: an opener over V was treated as returning: $(epochs_json "$W/v0.json")"
probe_done V 30 || fail "probe V didn't end"
jq_at "$W/V.json" '.error == null and .egresses == ["v"]' || fail "V: $(head -c 1000 "$W/V.json")"

# --- S, never probed: nothing to ask it for an Epoch, so the primary stays on V ----------------------------
pt_hold N dev-rdp-s 10000 --away-at-ms 1000 --show-at-ms 3000 \
  --scancodes --type 'echo typed-on-a-stock-host > n.txt' --type-at-ms 8000
away() { stats_at n0 "$N_SID" && jq_at "$W/n0.json" '.video.primary.lapsed == true'; }
wait_for 4 away || fail "S, away: the primary didn't lapse: $(epochs_json "$W/n0.json")"
# Shown at 3 s: R's forced Epoch came within about 2 s of that.
sleep 4
stats_at n1 "$N_SID"
jq_at "$W/n1.json" '.video.epochs.mode == "off" and .video.epochs.capable == null and .video.epochs.forced == 0
    and .video.epochs.returning == true and .video.primary == null and .gfx.readvertises == 0
    and .gfx.reconnects == 0' ||
  fail "S, never probed: it was asked for an Epoch, or the primary didn't stay on V: $(epochs_json "$W/n1.json")"
typed S n.txt typed-on-a-stock-host 6 || fail "S: typing over V didn't reach the shell"
probe_done N 30 || fail "probe N didn't end"
jq_at "$W/N.json" '.error == null and .egresses == ["passthrough", "v"] and .keyframes >= 1' ||
  fail "N: $(head -c 1000 "$W/N.json")"

# --- S, probed: no in-channel reset, so a forced Epoch reconnects by ARC ----------------------------------
ready dev-rdp-s 'epoch as text: no in-channel reset'
# The probe types at 11 s: the reconnect is over by 8 s (the wait below fails otherwise).
pt_hold T dev-rdp-s 13000 --away-at-ms 1000 --show-at-ms 3000 \
  --scancodes --type 'echo typed-after-a-reconnect > t.txt' --type-at-ms 11000
away() { stats_at t0 "$T_SID" && jq_at "$W/t0.json" '.video.primary.lapsed == true and .video.epochs.forced == 0'; }
wait_for 4 away || fail "S probed, away: the primary didn't lapse: $(epochs_json "$W/t0.json")"
reconnected() {
  stats_at t1 "$T_SID" &&
    jq_at "$W/t1.json" '.video.primary.attached == true and .video.primary.lapsed == false
      and .video.pacing == "primary" and .video.epochs.mode == "reconnect" and .video.epochs.forced == 1
      and .video.epochs.capable == true and .video.epochs.returning == false
      and .gfx.reconnects == 1 and .gfx.readvertises == 0'
}
wait_for 7 reconnected || fail "S probed, back: no return to passthrough at an ARC reconnect: $(epochs_json "$W/t1.json")"
typed S t.txt typed-after-a-reconnect 9 || fail "S: typing after the reconnect didn't reach the shell"
probe_done T 30 || fail "probe T didn't end"
jq_at "$W/T.json" ".error == null and .egresses == $BACK" || fail "T: $(head -c 1000 "$W/T.json")"
wait_for 5 adapters_are 0 || fail "an adapter is left after the probes closed"
echo ok
