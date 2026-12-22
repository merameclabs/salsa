#!/usr/bin/env bash
# Gate 34: resume within the replay bound, black-box, with `salsa-dev testenv rdp` (Planar) and
# `salsa-dev probe desktop --egress passthrough --drop-at-ms …` as the client.
# - full, within the bound: Resumed echoes display_seq, passthrough continues with no repaint, and
#   the composite equals the X screen after typing; the stats count the resume.
# - full, past the bound (the video plays while the probe is away 4 s): V, with a key frame.
# - full, --drop-fresh: V.
# - lean, within the bound: passthrough continues on the same adapter, with no display process.
# - lean, past the bound: the stats show pacing replay, then the target's output suppressed and
#   its frames holding; after the resume passthrough continues, unsuppressed, and composes to the
#   X screen once the video stops.
# - lean, --drop-fresh: lean_session.
# - lean, the probe killed: the adapter lingers (10 s here, longer than S's 5 s drop), then goes,
#   audited linger.
set -euo pipefail
source "$REPO_ROOT/checks/34-gfx-acks-resume-and-the/lib.sh"
trap cleanup34 EXIT

rdp_start A
{
  rdp_toml dev-rdp "$A_PORT" "$A_CERT" rdp-pw "$A_USER"
} >"$W/full.toml"
salsa_start --config "$W/full.toml"
secret rdp-pw dev-rdp "$A_PASSWORD"
wait_for 10 still A || fail "testenv A's screen isn't still"

typed() { # FILE TEXT: the testenv's shell wrote TEXT into FILE
  [[ -f $A_DIR/$1 ]] && grep -qx -- "$2" "$A_DIR/$1"
}

# --- full, within the bound -------------------------------------------------------------------------------
pt_hold R dev-rdp 9000 --drop-at-ms 1500
sleep 4
x11 A xdotool mousemove 100 100
x11 A xdotool type --delay 30 'echo after-the-resume > resumed.txt'
x11 A xdotool key Return
wait_for 5 typed resumed.txt after-the-resume || fail "typing after the resume didn't reach the shell"
stats_at r "$R_SID"
jq_at "$W/r.json" '.video.primary.resumes == 1 and .video.primary.attached and (.video.pacing | IN("primary", "both"))
    and .video.viewers.passthrough == 1 and .video.viewers.v == 0' ||
  fail "full after a resume: $(jq -c '{pacing: .video.pacing, viewers: .video.viewers, primary: (.video.primary | del(.frames))}' "$W/r.json" | head -c 1200)"
probe_done R 30 || fail "probe R didn't end"
jq_at "$W/R.json" '.error == null and .resumed.egress == "passthrough" and (.resumed.display_seq | type == "number")
    and .resumed.error == null and .egresses == ["passthrough"] and .keyframes == 0 and .closed == "client_closed"' ||
  fail "R: $(head -c 1200 "$W/R.json")"
screen_is A R

# --- full, past the bound ---------------------------------------------------------------------------------
video_on A
pt_hold B dev-rdp 9000 --drop-at-ms 1000 --drop-for-ms 4000
probe_done B 30 || fail "probe B didn't end"
jq_at "$W/B.json" '.error == null and .resumed.egress == "v" and .resumed.display_seq == null
    and .egresses == ["passthrough", "v"] and .keyframes >= 1' ||
  fail "B (away 4 s with the video playing): $(head -c 1200 "$W/B.json")"
video_off

# --- full, fresh ------------------------------------------------------------------------------------------
pt_hold P dev-rdp 6000 --drop-at-ms 1000 --drop-fresh
probe_done P 30 || fail "probe P didn't end"
jq_at "$W/P.json" '.error == null and .resumed.egress == "v" and .egresses == ["passthrough", "v"] and .keyframes >= 1' ||
  fail "P (--drop-fresh): $(head -c 1200 "$W/P.json")"
wait_for 5 adapters_are 0 || fail "an adapter is left after the full probes closed"
salsa_stop >/dev/null 2>&1 || fail "salsa serve didn't stop cleanly"

# --- lean -------------------------------------------------------------------------------------------------
{
  rdp_lean_toml dev-rdp "$A_PORT" "$A_CERT" rdp-pw "$A_USER"
} >"$W/lean.toml"
# The linger outlasts S's 5 s drop: a detached lean session ends at session_linger.
salsa_start --config "$W/lean.toml" --session-linger 10000
secret rdp-pw dev-rdp "$A_PASSWORD"
wait_for 10 still A || fail "testenv A's screen isn't still"

# Within the bound: the same adapter, no display process.
pt_hold L dev-rdp 8000 --drop-at-ms 1500
sleep 3
alive "$L_PID" || fail "lean session $L_SID's adapter is gone after the resume"
no_display "$L_SID" || fail "lean session $L_SID has a display process"
x11 A xdotool mousemove 100 100
x11 A xdotool type --delay 30 'echo lean-resumed > lean-resumed.txt'
x11 A xdotool key Return
wait_for 5 typed lean-resumed.txt lean-resumed || fail "typing after the lean resume didn't reach the shell"
probe_done L 30 || fail "probe L didn't end"
jq_at "$W/L.json" '.error == null and .resumed.egress == "passthrough" and (.resumed.display_seq | type == "number")
    and .egresses == ["passthrough"] and .closed == "client_closed"' || fail "L: $(head -c 1200 "$W/L.json")"
screen_is A L

# Past the bound: replay pacing, then the target's output suppressed while the probe is away.
video_on A
pt_hold S dev-rdp 15000 --drop-at-ms 1000 --drop-for-ms 5000
replaying() { stats_at s0 "$S_SID" && jq_at "$W/s0.json" '.video.pacing == "replay" and .video.primary.attached == false'; }
wait_for 3 replaying ||
  fail "lean, detached: $(jq -c '{pacing: .video.pacing, primary: (.video.primary | del(.frames))}' "$W/s0.json" | head -c 1000)"
suppressed() { stats_at s1 "$S_SID" && jq_at "$W/s1.json" '.gfx.suppressed == true and .gfx.suppress_outputs >= 1'; }
wait_for 3 suppressed || fail "lean, detached past the bound: the target's output wasn't suppressed: $(jq -c '{gfx: (.gfx | {suppressed, suppress_outputs, frames}), buffer: .video.primary.buffer}' "$W/s1.json")"
sleep 0.5
stats_at s2 "$S_SID"
jq_at "$W/s2.json" '.video.primary.attached == false' || fail "lean: the probe resumed before the suppressed target could be watched"
f1=$(frames_of "$W/s1.json") f2=$(frames_of "$W/s2.json")
# A frame the target had begun, and one in transit, may still come.
((f2 - f1 <= 2)) || fail "lean, suppressed: the target still sent frames ($f1 -> $f2)"
flowing() {
  stats_at s3 "$S_SID" &&
    jq_at "$W/s3.json" '.gfx.suppressed == false and .video.primary.attached and .video.pacing == "primary"' &&
    (($(frames_of "$W/s3.json") > f2 + 5))
}
wait_for 8 flowing || fail "lean, after the resume: output not allowed again, or no frames: $(jq -c '.gfx | {suppressed, frames}' "$W/s3.json")"
video_off
probe_done S 30 || fail "probe S didn't end"
jq_at "$W/S.json" '.error == null and .resumed.egress == "passthrough" and .egresses == ["passthrough"]' ||
  fail "S: $(head -c 1200 "$W/S.json")"
screen_is A S

# --drop-fresh: lean_session.
pt_hold G dev-rdp 6000 --drop-at-ms 1000 --drop-fresh
probe_done G 30 || fail "probe G didn't end"
jq_at "$W/G.json" '.resumed.error == "lean_session" and .resumed.egress == null' || fail "G (--drop-fresh): $(head -c 1200 "$W/G.json")"

# The probe killed: the session lingers for a resume, then ends.
pt_hold K dev-rdp 60000
kill -KILL "$K_PROBE"
sleep 1
alive "$K_PID" || fail "lean session $K_SID's adapter ended at once when its connection dropped; it should linger"
gone_within 15000 "$K_PID" || fail "lean session $K_SID's adapter outlived the 10 s linger by 6 s"
wait_for 5 closed_with "$K_SID" linger || fail "no session.closed with reason linger for $K_SID"
echo ok
