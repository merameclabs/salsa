#!/usr/bin/env bash
# Gate 26: an rdp session's cost on a 1080p office stream (`measure rdp_office`: T5f, and the
# adapter's share of D1's parsing), through the dev stats. A 1920x1080 `salsa-dev testenv rdp` and
# salsa serve --dev, with a V viewer held by `salsa-dev probe desktop`, which decodes nothing:
# 1. A second xterm (200x45+0+0, monospace 11 pt) under the pointer, its scrollback filled by
#    `seq 1 3000`, then `cat > /dev/null`, as gate 25's office.sh.
# 2. Once the stream is quiet (no frame forwarded for 1 s), the dev stats.
# 3. For about 30 s: typing at 6 characters a second (xdotool type --delay 166), Enter every 60
#    characters; every 5 s, 10 wheel notches up and then 10 down over the xterm.
# 4. The dev stats again. It prints {"frame_cpu_pct", "planar_decode_ms": {"n", "p50", "p95"},
#    "adapter_cpu_pct", "adapter_pss_mb", "frame_mb", "forwarded", "gfx_frames", "unacked_max",
#    "wire_kbps"}: CPU as each process's cpu_ms delta over the elapsed time; planar_decode_ms
#    salsa frame's; frame_mb its PSS plus its memfd; forwarded the display frames the adapter
#    forwarded in the window, gfx_frames the GFX frames it received, and wire_kbps their bytes before
#    ZGFX; unacked_max the most frames that waited for their acks at once, over the session.
set -euo pipefail
source "$REPO_ROOT/checks/26-rdp-desktop/lib.sh"
XT=""
TYPIST=""
# shellcheck disable=SC2086  # each is a pid or empty
trap 'kill $TYPIST $XT 2>/dev/null || true; cleanup26' EXIT

rdp_start O --size 1920x1080
rdp_toml dev-rdp "$O_PORT" "$O_CERT" dev-rdp-pw "$O_USER" >"$W/salsa.toml"
ram_state # the recording on a disk that stalls would pace the host, not salsa frame (lib.sh)
salsa_start --config "$W/salsa.toml"
secret dev-rdp-pw dev-rdp "$O_PASSWORD"
hold_desktop D dev-rdp 120000
display_pids D

# env execs xterm, so $! is the xterm (x11 in the background would be a subshell's pid).
env -u WAYLAND_DISPLAY -u XDG_SESSION_TYPE -u XAUTHORITY DISPLAY="$O_DISPLAY" \
  xterm -geometry 200x45+0+0 -fa monospace -fs 11 -e bash --noprofile --norc >/dev/null 2>&1 &
XT=$!
timeout 10 env -u WAYLAND_DISPLAY -u XDG_SESSION_TYPE -u XAUTHORITY DISPLAY="$O_DISPLAY" \
  xdotool search --sync --pid "$XT" >/dev/null || fail "the office xterm didn't map within 10 s"
# Keys go to the window under the pointer: there is no window manager.
x11 O xdotool mousemove 960 500
x11 O xdotool type --delay 20 'seq 1 3000'
x11 O xdotool key Return
x11 O xdotool type --delay 20 'cat > /dev/null'
x11 O xdotool key Return

frames_now() { # the display frames the adapter forwarded so far; nothing if the stats can't be read.
  # Not gfx.frames: the shadow server repaints 32 times a second whether or not anything changed.
  curl -sS -k -o "$W/q.json" "$SALSA_URL/api/dev/sessions/$D_SID/stats" 2>/dev/null &&
    jq -er '.frames | numbers' "$W/q.json" 2>/dev/null
}
quiet() { # true once no frame was forwarded for 1 s
  local a b
  a=$(frames_now) || return 1
  sleep 1
  b=$(frames_now) || return 1
  [[ -n $a && $a == "$b" ]]
}
wait_for 20 quiet || fail "the stream didn't go quiet within 20 s: $(head -c 400 "$W/q.json")"

dev_stats "$D_SID" "$W/s0.json"
t0=$(stamp)
text=""
for line in "Salsa relays this desktop from RDP's graphics pipeline, which" \
  "it decodes once at the gateway; this line is typed at six" \
  "characters a second, while the wheel scrolls the terminal."; do
  text+="${line:0:59}"$'\n'
done
x11 O xdotool type --delay 166 "$text" &
TYPIST=$!
sleep 2
for _ in 1 2 3 4 5 6; do
  x11 O xdotool click --repeat 10 --delay 30 4
  x11 O xdotool click --repeat 10 --delay 30 5
  sleep 4.4
done
wait "$TYPIST" || fail "xdotool type failed"
TYPIST=""
ms=$(ms_since "$t0")
dev_stats "$D_SID" "$W/s1.json"

jq -n --slurpfile a "$W/s0.json" --slurpfile b "$W/s1.json" --argjson ms "$ms" '
  $a[0] as $x | $b[0] as $y |
  def r1: . * 10 | round / 10;
  {
    frame_cpu_pct: (($y.video.frame.cpu_ms - $x.video.frame.cpu_ms) / $ms * 100 | r1),
    planar_decode_ms: $y.video.frame.decode_ms,
    adapter_cpu_pct: (($y.cpu_ms - $x.cpu_ms) / $ms * 100 | r1),
    adapter_pss_mb: ($y.pss_kb / 1024 | r1),
    frame_mb: (($y.video.frame.pss_kb + $y.video.frame.memfd_kb) / 1024 | r1),
    forwarded: ($y.frames - $x.frames),
    gfx_frames: ($y.gfx.frames - $x.gfx.frames),
    unacked_max: $y.gfx.unacked_max,
    wire_kbps: (($y.gfx.wire_bytes - $x.gfx.wire_bytes) * 8 / $ms | r1),
    elapsed_ms: $ms
  }' >"$W/office.json" || fail "the dev stats lack a field: $(head -c 600 "$W/s1.json")"
jq -e '[.frame_cpu_pct, .planar_decode_ms.p50, .adapter_cpu_pct, .adapter_pss_mb, .frame_mb, .forwarded, .gfx_frames,
    .unacked_max, .wire_kbps]
    | all(type == "number")' "$W/office.json" >/dev/null || fail "unexpected numbers: $(cat "$W/office.json")"
cat "$W/office.json"
