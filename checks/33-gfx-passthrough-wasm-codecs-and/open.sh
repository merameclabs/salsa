#!/usr/bin/env bash
# Gate 33: passthrough in a `full` session, black-box. The target is `salsa-dev testenv rdp`,
# FreeRDP's shadow server sending Planar, which is lossless. The client is `salsa-dev probe desktop
# --egress passthrough`, which composes the display stream with salsa frame's model in its own
# process and sends `Presented` after each frame it applied.
# - The open: egress passthrough, no video, a composite equal to the X screen's RGB, frames
#   presented, one epoch, closed by Close.
# - Typing as scancodes reaches the shell, and the composite equals the X screen after it.
# - The dev stats while it is held: class full, one passthrough viewer, the primary pacing (both, or
#   primary), presented set, passthrough_ms measured, every frame acked but those in flight; salsa
#   frame and salsa encode run, and salsa frame's picture equals the X screen's.
# - --no-present: the acks stop while frames wait for them.
# - A vnc target asked for passthrough opens over V.
set -euo pipefail
source "$REPO_ROOT/checks/33-gfx-passthrough-wasm-codecs-and/lib.sh"
trap cleanup33 EXIT

rdp_start A
vnc_start V
{
  rdp_toml dev-rdp "$A_PORT" "$A_CERT" rdp-pw "$A_USER"
  vnc_toml dev-vnc "$V_PORT"
} >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"
secret rdp-pw dev-rdp "$A_PASSWORD"

# The xterm is idle: the screen is still, so a composite can equal it.
screen_still() { still A; }
wait_for 10 screen_still || fail "testenv A's screen isn't still"

# --- The open ------------------------------------------------------------------------------------------
pt_desktop o1 dev-rdp --hold-ms 3000
[[ $RC == 0 ]] || fail "o1: the probe exited $RC: $(tail -c 600 "$W/o1.err")"
jq -e '.error == null and .egress == "passthrough" and .codec == null and .keyframes == 0
    and (.first_frame_ms | type == "number" and . <= 5000) and .frames >= 1 and .epochs == 1
    and (.presented | type == "number" and . >= 1) and .composite.width == 1024 and .composite.height == 768
    and .closed == "client_closed"' "$W/o1.json" >/dev/null ||
  fail "o1: $(cat "$W/o1.json") $(tail -c 400 "$W/o1.err")"
want=$(xwd_rgb A) || fail "xwd failed on testenv A"
got=$(composite_of o1) || fail "o1 has no composite"
[[ $got == "$want" ]] || fail "o1's composite ($got) isn't the X screen ($want)"

# --- Typing, and the dev stats while held ---------------------------------------------------------------
pt_hold P dev-rdp 15000 --type 'echo typed-over-passthrough > pt.txt' --scancodes
display_pids P
typed() { [[ -f $A_DIR/pt.txt ]] && grep -qx 'typed-over-passthrough' "$A_DIR/pt.txt"; }
wait_for 5 typed || fail "typing as scancodes didn't reach the shell: $(cat "$A_DIR/pt.txt" 2>/dev/null)"
pt_stats() {
  stats_at stats-p "$P_SID" &&
    jq -e '.video.class == "full" and (.video.pacing | IN("primary", "both"))
      and .video.viewers == {"v": 0, "rects": 0, "passthrough": 1}
      and (.video.presented | type == "number" and . >= 1)
      and (.video.passthrough_ms | .n >= 1 and (.p50 | type == "number") and (.p95 | type == "number"))
      and (.video.frame.pid | type == "number") and (.gfx.acked >= 1) and (.gfx.frames - .gfx.acked <= 6)' \
      "$W/stats-p.json" >/dev/null
}
wait_for 10 pt_stats || fail "the passthrough session's dev stats: $(jq -c '{video: (.video | del(.frame, .encode)), gfx}' "$W/stats-p.json" | head -c 1200)"
wait_for 10 same_picture A "$P_SID" ||
  fail "salsa frame's picture ($(picture A "$P_SID" || true)) isn't the X screen ($(xwd_rgb A || true))"
probe_done P 30 || fail "the typing probe didn't end"
jq -e '.error == null and .egress == "passthrough" and .closed == "client_closed"' "$W/P.json" >/dev/null ||
  fail "P: $(cat "$W/P.json")"
want=$(xwd_rgb A) || fail "xwd failed on testenv A"
got=$(composite_of P) || fail "P has no composite"
[[ $got == "$want" ]] || fail "P's composite after typing ($got) isn't the X screen ($want)"

# --- No presents, no acks -------------------------------------------------------------------------------
pt_hold N dev-rdp 8000 --no-present
x11 A xdotool mousemove 100 100
x11 A xdotool type --delay 30 'echo waiting-for-acks'
sleep 1
stats_at n0 "$N_SID"
sleep 2
stats_at n1 "$N_SID"
jq -e --slurpfile a "$W/n0.json" '(.video.pacing | IN("primary", "both")) and .video.presented == null
    and .gfx.acked == $a[0].gfx.acked and .gfx.frames > .gfx.acked' "$W/n1.json" >/dev/null ||
  fail "with no Presented the acks moved, or no frame waited: $(jq -c '[.video.pacing, .video.presented, .gfx.frames, .gfx.acked]' "$W/n0.json" "$W/n1.json")"
probe_done N 30 || fail "the --no-present probe didn't end"
jq -e '.error == null and .presented == 0 and .closed == "client_closed"' "$W/N.json" >/dev/null ||
  fail "N: $(cat "$W/N.json")"

# --- A vnc target asked for passthrough gets V ----------------------------------------------------------
pt_desktop vn dev-vnc --hold-ms 2000
[[ $RC == 0 ]] || fail "vn: the probe exited $RC: $(tail -c 600 "$W/vn.err")"
jq -e '.error == null and .egress == "v" and .keyframes >= 1 and .composite == null and .closed == "client_closed"' \
  "$W/vn.json" >/dev/null || fail "vn: a vnc target asked for passthrough: $(cat "$W/vn.json")"

wait_for 5 adapters_are 0 || fail "an adapter is left after the probes closed"
echo ok
