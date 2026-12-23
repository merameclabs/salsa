#!/usr/bin/env bash
# Gate 25: V's cost on a 1080p office stream (`measure office`, T5v, T5f and T2v's gateway share),
# through the dev stats. A 1920x1080 testenv and salsa serve --dev, with a V viewer held by
# `salsa-dev probe desktop --egress v`, which reads the stream and decodes nothing, and stands for
# the person at the keys: xdotool types and scrolls on the X display, which the edge doesn't see,
# so the probe's `--attend` gives the edge the input a person's typing and wheel would. Without
# it the edge paces the native rung as output nobody is typing at (15 pictures a second), and the
# gateway samples would count that pace's wait, which no person at the keys has:
# 1. A second xterm (200x45+0+0, monospace 11 pt) under the pointer, its scrollback filled by
#    `seq 1 3000`, then `cat > /dev/null`. 45 rows of about 22 px fit the 1080 px screen, so the
#    line being typed is on it (60 rows put it below the bottom edge).
# 2. Once the stream is quiet (no access unit for 1 s), the dev stats.
# 3. For about 30 s: typing at 6 characters a second (xdotool type --delay 166), Enter every 60
#    characters; every 5 s, 10 wheel notches up and then 10 down over the xterm.
# 4. The dev stats again. It prints {"encode_cpu_pct", "frame_cpu_pct", "gateway_ms": {"n", "p50",
#    "p95"}, "frame_mb", "encode_pss_mb", "kbps", "frames"}: CPU as each process's cpu_ms delta over
#    the elapsed time, frame_mb as salsa frame's PSS plus its memfd, kbps and frames from salsa
#    encode's bytes and access units over the window, and "encoder", the stats' encoder.
# With SALSA_GPU_TOML, a TOML text appended to the server's config, such as a [gpu] table: the
# encoder is then the GPU broker, whose process's CPU and PSS the stats report.
# Unset, the check is as before. SALSA_OFFICE_TOML is appended likewise, for any other setting:
# with `[recording] audit_track = true` (the audit track recorded at the source) the JSON's
# "audit" has the track's pictures, key frames and kbps over the window and its draw-and-encode
# time's p95 in ms ("audit" is null without it); its CPU and memory are salsa frame's.
set -euo pipefail
source "$REPO_ROOT/checks/25-v-gateway-h264/lib.sh"
XT=""
TYPIST=""
# shellcheck disable=SC2086  # each is a pid or empty
trap 'kill $TYPIST $XT 2>/dev/null || true; cleanup25' EXIT

vnc_start O --size 1920x1080
video_toml dev-vnc "$O_PORT" >"$W/salsa.toml"
if [[ -n ${SALSA_GPU_TOML:-} ]]; then printf '\n%s\n' "$SALSA_GPU_TOML" >>"$W/salsa.toml"; fi
if [[ -n ${SALSA_OFFICE_TOML:-} ]]; then printf '\n%s\n' "$SALSA_OFFICE_TOML" >>"$W/salsa.toml"; fi
salsa_start --config "$W/salsa.toml"
hold_desktop D dev-vnc 120000 --egress v --attend 960,500,100
if [[ -n ${SALSA_GPU_TOML:-} ]]; then
  # Through a GPU broker there is no salsa encode child: wait for salsa frame alone.
  for ((i = 0; i < 500; i++)); do display_of frame "$D_SID" >/dev/null && break; sleep 0.01; done
  display_of frame "$D_SID" >/dev/null || fail "desktop session $D_SID has no 'salsa frame' child of salsa serve"
else
  display_pids D
fi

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

frames_now() { # salsa encode's access units so far; nothing if the stats can't be read
  curl -sS -k -o "$W/q.json" "$SALSA_URL/api/dev/sessions/$D_SID/stats" 2>/dev/null &&
    jq -er '.video.encode.frames | numbers' "$W/q.json" 2>/dev/null
}
quiet() { # true once no access unit came for 1 s
  local a b
  a=$(frames_now) || return 1
  sleep 1
  b=$(frames_now) || return 1
  [[ -n $a && $a == "$b" ]]
}
# From here to the second stats every CPU stays awake: the window measures the CPU time of two
# processes that wake 20 times a second, and the reference machine's host slows a vCPU that just
# woke.
keep_awake
wait_for 20 quiet || fail "the stream didn't go quiet within 20 s: $(head -c 400 "$W/q.json")"

dev_stats "$D_SID" "$W/s0.json"
t0=$(stamp)
text=""
for line in "Salsa sends this desktop to the browser as video, decoded by" \
  "WebCodecs; this line is typed at six characters a second, as" \
  "a person types a document, while the wheel scrolls the page."; do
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
let_sleep

jq -n --slurpfile a "$W/s0.json" --slurpfile b "$W/s1.json" --argjson ms "$ms" '
  ($a[0].video) as $x | ($b[0].video) as $y |
  def r1: . * 10 | round / 10;
  {
    encode_cpu_pct: (($y.encode.cpu_ms - $x.encode.cpu_ms) / $ms * 100 | r1),
    frame_cpu_pct: (($y.frame.cpu_ms - $x.frame.cpu_ms) / $ms * 100 | r1),
    gateway_ms: $y.gateway_ms,
    frame_mb: (($y.frame.pss_kb + $y.frame.memfd_kb) / 1024 | r1),
    encode_pss_mb: ($y.encode.pss_kb / 1024 | r1),
    kbps: (($y.encode.bytes - $x.encode.bytes) * 8 / $ms | r1),
    frames: ($y.encode.frames - $x.encode.frames),
    elapsed_ms: $ms,
    encoder: $y.encode.encoder,
    audit: (if $y.frame.audit then {
      pictures: ($y.frame.audit.pictures - $x.frame.audit.pictures),
      keys: ($y.frame.audit.keys - $x.frame.audit.keys),
      kbps: (($y.frame.audit.bytes - $x.frame.audit.bytes) * 8 / $ms | r1),
      encode_ms_p95: ($y.frame.audit.encode_us.p95 / 1000 | r1)
    } else null end)
  }' >"$W/office.json" || fail "the dev stats lack a field: $(head -c 600 "$W/s1.json")"
jq -e '[.encode_cpu_pct, .frame_cpu_pct, .gateway_ms.p50, .gateway_ms.p95, .frame_mb, .encode_pss_mb, .kbps, .frames]
    | all(type == "number")' "$W/office.json" >/dev/null || fail "unexpected numbers: $(cat "$W/office.json")"
cat "$W/office.json"
