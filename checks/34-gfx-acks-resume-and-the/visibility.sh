#!/usr/bin/env bash
# Gate 34: hidden, away and visible and Lost, black-box, with `salsa-dev testenv rdp` (Planar)
# playing ffplay's testsrc2, and the probe sending Visibility and Lost at set times.
# - full, hidden: the stream still flows, and the slot stops pacing (pacing frame); visible again:
#   the primary pacing again (both, or primary), and passthrough throughout.
# - full, away: the slot lapses and gets no more channel 16; visible again: V, with a key frame.
# - lean, away: the target's output is suppressed and its frames hold; visible again: output
#   allowed, frames flow, and the composite equals the X screen once the video stops.
# - V, away: the encoder is held (the only V viewer is away); visible again: a second key frame.
# - Lost: full passthrough goes to V; lean ends as display_lost, audited; V gets a key frame.
set -euo pipefail
source "$REPO_ROOT/checks/34-gfx-acks-resume-and-the/lib.sh"
trap cleanup34 EXIT

rdp_start A
{
  rdp_toml dev-rdp "$A_PORT" "$A_CERT" rdp-pw "$A_USER"
} >"$W/full.toml"
salsa_start --config "$W/full.toml"
secret rdp-pw dev-rdp "$A_PASSWORD"
video_on A

# --- full, hidden -----------------------------------------------------------------------------------------
pt_hold H dev-rdp 7000 --hide-at-ms 1000 --show-at-ms 4000
hidden() { stats_at h0 "$H_SID" && jq_at "$W/h0.json" '.video.primary.visibility == "hidden" and .video.pacing == "frame"'; }
wait_for 4 hidden || fail "full, hidden: $(jq -c '{pacing: .video.pacing, primary: (.video.primary | del(.frames))}' "$W/h0.json" | head -c 1000)"
sleep 1
stats_at h1 "$H_SID"
jq_at "$W/h1.json" '.video.primary.visibility == "hidden"' || fail "full: the probe was shown again too soon to watch it hidden"
(($(sent_of "$W/h1.json") > $(sent_of "$W/h0.json"))) || fail "full, hidden: the stream stopped ($(sent_of "$W/h0.json") -> $(sent_of "$W/h1.json"))"
shown() { stats_at h2 "$H_SID" && jq_at "$W/h2.json" '.video.primary.visibility == "visible" and (.video.pacing | IN("primary", "both"))'; }
wait_for 5 shown || fail "full, visible again: $(jq -c '{pacing: .video.pacing, visibility: .video.primary.visibility}' "$W/h2.json")"
probe_done H 30 || fail "probe H didn't end"
jq_at "$W/H.json" '.error == null and .egresses == ["passthrough"] and .keyframes == 0 and .visibility == "visible"' ||
  fail "H: $(head -c 1000 "$W/H.json")"

# --- full, away -------------------------------------------------------------------------------------------
pt_hold Y dev-rdp 8000 --away-at-ms 1000 --show-at-ms 5000
lapsed() { stats_at y0 "$Y_SID" && jq_at "$W/y0.json" '.video.primary.visibility == "away" and .video.primary.lapsed == true and .video.pacing == "frame"'; }
wait_for 4 lapsed || fail "full, away: $(jq -c '{pacing: .video.pacing, primary: (.video.primary | del(.frames))}' "$W/y0.json" | head -c 1000)"
sleep 1
stats_at y1 "$Y_SID"
jq_at "$W/y1.json" '.video.primary.visibility == "away"' || fail "full: the probe came back too soon to watch it away"
(($(sent_of "$W/y1.json") == $(sent_of "$W/y0.json"))) || fail "full, away: channel 16 still flowed ($(sent_of "$W/y0.json") -> $(sent_of "$W/y1.json"))"
probe_done Y 30 || fail "probe Y didn't end"
jq_at "$W/Y.json" '.error == null and .egresses == ["passthrough", "v"] and .keyframes >= 1' || fail "Y: $(head -c 1000 "$W/Y.json")"

# --- V, away ----------------------------------------------------------------------------------------------
hold_desktop V dev-rdp 7000 --egress v --away-at-ms 1000 --show-at-ms 3500
held() { stats_at v0 "$V_SID" && jq_at "$W/v0.json" '.video.encode.held == true and .video.primary == null'; }
wait_for 3 held || fail "V, away: the encoder isn't held: $(jq -c '.video.encode' "$W/v0.json" | head -c 600)"
probe_done V 30 || fail "probe V didn't end"
jq_at "$W/V.json" '.error == null and .egresses == ["v"] and .keyframes >= 2' || fail "V: $(head -c 1000 "$W/V.json")"

# --- Lost, full and V -------------------------------------------------------------------------------------
pt_hold O dev-rdp 6000 --lost-at-ms 1000
probe_done O 30 || fail "probe O didn't end"
jq_at "$W/O.json" '.error == null and .egresses == ["passthrough", "v"] and .keyframes >= 1' || fail "O (Lost, full): $(head -c 1000 "$W/O.json")"
hold_desktop Q dev-rdp 6000 --egress v --lost-at-ms 1000
probe_done Q 30 || fail "probe Q didn't end"
jq_at "$W/Q.json" '.error == null and .egresses == ["v"] and .keyframes >= 2 and .closed == "client_closed"' ||
  fail "Q (Lost, V): $(head -c 1000 "$W/Q.json")"
wait_for 5 adapters_are 0 || fail "an adapter is left after the full probes closed"
salsa_stop >/dev/null 2>&1 || fail "salsa serve didn't stop cleanly"

# --- lean, away -------------------------------------------------------------------------------------------
{
  rdp_lean_toml dev-rdp "$A_PORT" "$A_CERT" rdp-pw "$A_USER"
} >"$W/lean.toml"
salsa_start --config "$W/lean.toml"
secret rdp-pw dev-rdp "$A_PASSWORD"
pt_hold S dev-rdp 12000 --away-at-ms 1000 --show-at-ms 5000
suppressed() {
  stats_at s1 "$S_SID" &&
    jq_at "$W/s1.json" '.video.primary.visibility == "away" and .video.primary.lapsed == false
      and .gfx.suppressed == true and .gfx.suppress_outputs >= 1'
}
wait_for 4 suppressed || fail "lean, away: $(jq -c '{gfx: (.gfx | {suppressed, suppress_outputs, frames}), primary: (.video.primary | del(.frames))}' "$W/s1.json" | head -c 1000)"
sleep 1
stats_at s2 "$S_SID"
jq_at "$W/s2.json" '.video.primary.visibility == "away"' || fail "lean: the probe came back too soon to watch it away"
f1=$(frames_of "$W/s1.json") f2=$(frames_of "$W/s2.json")
((f2 - f1 <= 2)) || fail "lean, away: the suppressed target still sent frames ($f1 -> $f2)"
flowing() {
  stats_at s3 "$S_SID" &&
    jq_at "$W/s3.json" '.gfx.suppressed == false and .video.primary.visibility == "visible"' &&
    (($(frames_of "$W/s3.json") > f2 + 5))
}
wait_for 6 flowing || fail "lean, visible again: $(jq -c '.gfx | {suppressed, frames}' "$W/s3.json")"
video_off
probe_done S 30 || fail "probe S didn't end"
jq_at "$W/S.json" '.error == null and .egresses == ["passthrough"] and .closed == "client_closed"' || fail "S: $(head -c 1000 "$W/S.json")"
screen_is A S

# --- Lost, lean -------------------------------------------------------------------------------------------
pt_hold X dev-rdp 8000 --lost-at-ms 1000
probe_done X 30 || fail "probe X didn't end"
jq_at "$W/X.json" '.closed == "display_lost"' || fail "X (Lost, lean): $(head -c 1000 "$W/X.json")"
gone_within 5000 "$X_PID" || fail "lean session $X_SID's adapter outlived display_lost by 5 s"
wait_for 5 closed_with "$X_SID" display_lost || fail "no session.closed with reason display_lost for $X_SID"
echo ok
