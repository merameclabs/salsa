#!/usr/bin/env bash
# Gate 27: a Progressive rdp session's cost on a 1080p office stream (`measure rdp_progressive`:
# T5f), through the dev stats. A 1920x1080 `salsa-dev testenv rdp --codec progressive` and salsa
# serve --dev, with a V viewer held by `salsa-dev probe desktop`, which decodes nothing. The load is
# gate 26's office.sh's:
# 1. A second xterm (200x45+0+0, monospace 11 pt) under the pointer, its scrollback filled by
#    `seq 1 3000`, then `cat > /dev/null`.
# 2. The dev stats, once the session has forwarded 60 frames.
# 3. For about 30 s: typing at 6 characters a second (xdotool type --delay 166), Enter every 60
#    characters; every 5 s, 10 wheel notches up and then 10 down over the xterm.
# 4. The dev stats again. It prints {"progressive_decode_ms": {"n", "p50", "p95"}, "frame_mb",
#    "fps", "forwarded", "unacked_max", "frame_cpu_pct", "adapter_cpu_pct", "wire_kbps",
#    "elapsed_ms"}: progressive_decode_ms is salsa frame's progressive_ms (its decoding thread's
#    CPU time); frame_mb its PSS plus its memfd; fps the GFX frames the adapter received a second
#    in the window, and forwarded the display frames it forwarded (every one: a Progressive
#    repaint is never dropped); unacked_max the most frames that waited for their acks at once,
#    over the session; CPU as each process's cpu_ms delta over the elapsed time; wire_kbps the
#    graphics channel's bytes.
#    This target repaints its whole screen 32 times a second, so the CPU numbers have no limit.
# SALSA_OFFICE_TOML, a TOML text, is appended to the server's config (`[recording] audit_track =
# true` for the audit track's cost, which is salsa frame's); unset, the check is as before.
set -euo pipefail
source "$REPO_ROOT/checks/27-rdp-windows-codecs/lib.sh"
XT=""
TYPIST=""
# shellcheck disable=SC2086  # each is a pid or empty
trap 'kill $TYPIST $XT 2>/dev/null || true; cleanup27' EXIT

rdp_start O --size 1920x1080 --codec progressive
rdp_toml dev-rdp-progressive "$O_PORT" "$O_CERT" prog-pw "$O_USER" >"$W/salsa.toml"
if [[ -n ${SALSA_OFFICE_TOML:-} ]]; then printf '\n%s\n' "$SALSA_OFFICE_TOML" >>"$W/salsa.toml"; fi
ram_state # the recording on a disk that stalls would pace the host, not salsa frame (lib.sh)
salsa_start --config "$W/salsa.toml"
secret prog-pw dev-rdp-progressive "$O_PASSWORD"
hold_desktop D dev-rdp-progressive 120000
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

flowing() { # the session has forwarded 60 frames, all of them Progressive
  curl -sS -k -o "$W/q.json" "$SALSA_URL/api/dev/sessions/$D_SID/stats" 2>/dev/null &&
    jq -e '.frames >= 60 and ((.gfx.codecs | keys) == ["progressive"])' "$W/q.json" >/dev/null 2>&1
}
wait_for 20 flowing || fail "the Progressive session didn't forward 60 frames within 20 s: $(head -c 400 "$W/q.json")"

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
    progressive_decode_ms: $y.video.frame.progressive_ms,
    frame_mb: (($y.video.frame.pss_kb + $y.video.frame.memfd_kb) / 1024 | r1),
    fps: (($y.gfx.frames - $x.gfx.frames) * 1000 / $ms | r1),
    forwarded: ($y.frames - $x.frames),
    unacked_max: $y.gfx.unacked_max,
    frame_cpu_pct: (($y.video.frame.cpu_ms - $x.video.frame.cpu_ms) / $ms * 100 | r1),
    adapter_cpu_pct: (($y.cpu_ms - $x.cpu_ms) / $ms * 100 | r1),
    wire_kbps: (($y.gfx.wire_bytes - $x.gfx.wire_bytes) * 8 / $ms | r1),
    elapsed_ms: $ms
  }' >"$W/office.json" || fail "the dev stats lack a field: $(head -c 600 "$W/s1.json")"
jq -e '[.progressive_decode_ms.p50, .frame_mb, .fps, .forwarded, .unacked_max, .frame_cpu_pct, .adapter_cpu_pct,
    .wire_kbps] | all(type == "number")' "$W/office.json" >/dev/null || fail "unexpected numbers: $(cat "$W/office.json")"
jq -e '(.gfx.codecs | keys) == ["progressive"] and .gfx.dropped == 0' "$W/s1.json" >/dev/null ||
  fail "the session forwarded another codec, or dropped a frame: $(jq -c .gfx "$W/s1.json")"
cat "$W/office.json"
