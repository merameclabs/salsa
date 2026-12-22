#!/usr/bin/env bash
# Gate 34: the primary's egress pacer and an honest queueDepth, black-box, on loopback with
# `salsa-dev testenv rdp` (Planar) and `salsa-dev probe desktop --egress passthrough`.
# - full over WSS while the xterm types: pacing both (or primary); frames acked ahead of their
#   Presented; min_rtt measured; the frames carry received_ms; the adapter's queueDepth above 0;
#   link wss with no window (the link also names its rate, chunk and TCP_NOTSENT_LOWAT).
# - full over WebTransport: link webtransport, with a send window within 64 KiB-16 MiB.
# - --no-received: frames go overdue, and the acks follow the presents.
# - lean: pacing primary, and queueDepth above 0.
set -euo pipefail
source "$REPO_ROOT/checks/34-gfx-acks-resume-and-the/lib.sh"
trap cleanup34 EXIT

rdp_start A
{
  rdp_toml dev-rdp "$A_PORT" "$A_CERT" rdp-pw "$A_USER"
} >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"
secret rdp-pw dev-rdp "$A_PASSWORD"

# typing NAME: types a burst into testenv NAME's xterm, so that the target sends frames.
typing() {
  x11 "$1" xdotool mousemove 100 100
  x11 "$1" xdotool type --delay 40 'echo acked-ahead-of-the-presents'
  x11 "$1" xdotool key Return
}

# --- full, WSS ------------------------------------------------------------------------------------------
# The probe presents 16 ms after it applies a frame, as a page presents at its next animation frame:
# salsa frame offers each picture to salsa encode before its Done, so on loopback a probe that
# presents at once always presents first, and full's acks (which wait for salsa frame too) can't run
# ahead of the presents.
pt_hold F dev-rdp 8000 --present-delay-ms 16
typing A
sleep 1
ahead() {
  stats_at f "$F_SID" &&
    jq_at "$W/f.json" '(.video.pacing | IN("primary", "both")) and .video.primary.acked_ahead >= 1
      and (.video.primary.min_rtt_ms | type == "number")
      and ([.video.primary.frames[] | select(.received_ms != null)] | length >= 1)
      and .gfx.queue_depth.max > 0
      and .video.primary.link.transport == "wss" and .video.primary.link.send_window == null'
}
wait_for 6 ahead || fail "full over WSS: no ack ahead of a Presented, or no queueDepth: $(jq -c '{pacing: .video.pacing, primary: (.video.primary | del(.frames)), qd: .gfx.queue_depth}' "$W/f.json" | head -c 1500)"
probe_done F 20 || fail "the WSS probe didn't end"
jq_at "$W/F.json" '.error == null and .egress == "passthrough" and .received >= 1 and .closed == "client_closed"' ||
  fail "F: $(head -c 800 "$W/F.json")"

# --- full, WebTransport -------------------------------------------------------------------------------------
pt_hold T dev-rdp 6000 --transport webtransport
typing A
windowed() {
  stats_at t "$T_SID" &&
    jq_at "$W/t.json" '.video.primary.link.transport == "webtransport"
      and (.video.primary.link.send_window | type == "number" and . >= 65536 and . <= 16777216)'
}
wait_for 5 windowed || fail "full over WebTransport: link $(jq -c '.video.primary.link' "$W/t.json")"
probe_done T 20 || fail "the WebTransport probe didn't end"

# --- --no-received: overdue, so the acks follow the presents ------------------------------------------------
pt_hold N dev-rdp 8000 --no-received
typing A
sleep 2
typing A
sleep 1
stats_at n "$N_SID"
# The frames acked (`video.acked`, the newest FramesDone, in SWP frames as `presented` is; the
# adapter's `gfx.acked` counts GFX frames, empty ones included, which it acks at once).
jq_at "$W/n.json" '.video.primary.overdue == true and .video.primary.received == null
    and (.video.presented | type == "number") and (.video.acked | type == "number")
    and .video.acked <= .video.presented' ||
  fail "--no-received: the acks ran ahead of the presents: $(jq -c '{acked: .video.acked, gfx_acked: .gfx.acked, presented: .video.presented, primary: (.video.primary | del(.frames))}' "$W/n.json" | head -c 1200)"
probe_done N 20 || fail "the --no-received probe didn't end"
jq_at "$W/N.json" '.error == null and .received == 0' || fail "N: $(head -c 800 "$W/N.json")"
salsa_stop >/dev/null 2>&1 || fail "salsa serve didn't stop cleanly"

# --- lean -------------------------------------------------------------------------------------------------
{
  rdp_lean_toml dev-rdp "$A_PORT" "$A_CERT" rdp-pw "$A_USER"
} >"$W/lean.toml"
salsa_start --config "$W/lean.toml"
secret rdp-pw dev-rdp "$A_PASSWORD"
pt_hold L dev-rdp 8000
typing A
lean_ahead() {
  stats_at l "$L_SID" &&
    jq_at "$W/l.json" '.video.class == "lean" and .video.pacing == "primary" and .gfx.queue_depth.max > 0'
}
wait_for 6 lean_ahead || fail "lean: $(jq -c '{class: .video.class, pacing: .video.pacing, qd: .gfx.queue_depth}' "$W/l.json")"
probe_done L 20 || fail "the lean probe didn't end"
wait_for 5 adapters_are 0 || fail "an adapter is left after the probes closed"
echo ok
