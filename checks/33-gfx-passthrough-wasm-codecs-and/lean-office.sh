#!/usr/bin/env bash
# Gate 33: a lean session's server side on a 1080p office stream (`measure pt_lean`: D3, T1, T5). A
# lean `salsa serve --dev`, a 1920x1080 `salsa-dev testenv rdp --codec progressive`, and `salsa-dev
# probe desktop --egress passthrough` as the client, which composes every frame with salsa frame's
# model in its own process and presents it. The load is gate 27's office.sh's:
# 1. A second xterm (200x45+0+0, monospace 11 pt) under the pointer, its scrollback filled by
#    `seq 1 3000`, then `cat > /dev/null`.
# 2. The dev stats, once the session has forwarded 60 frames; the CPUs kept awake from here.
# 3. For about 30 s: typing at 6 characters a second (xdotool type --delay 166), Enter every 60
#    characters; every 5 s, 10 wheel notches up and then 10 down over the xterm. The session's
#    salsa frame and salsa encode processes are counted at each of the six wheel bursts.
# 4. The dev stats again. It prints {"display_processes", "adapter_cpu_pct", "adapter_pss_mb",
#    "gateway_ms": {"n", "p50", "p95"}, "unacked_max", "fps", "wire_kbps", "edge_cpu_pct",
#    "probe_cpu_pct", "elapsed_ms"}:
#    - display_processes: the most of them at any count;
#    - adapter_cpu_pct: the adapter's own cpu_ms delta over the window; adapter_pss_mb its own
#      pss_kb at the end (a sandboxed process's smaps can't be read from outside);
#    - gateway_ms: video.passthrough_ms at the end;
#    - unacked_max: gfx.unacked_max over the session; fps: GFX frames a second in the window;
#    - wire_kbps: the graphics channel's bytes; edge_cpu_pct and probe_cpu_pct from /proc/PID/stat,
#      for the report.
set -euo pipefail
source "$REPO_ROOT/checks/33-gfx-passthrough-wasm-codecs-and/lib.sh"
XT=""
TYPIST=""
# shellcheck disable=SC2086  # each is a pid or empty
trap 'kill $TYPIST $XT 2>/dev/null || true; cleanup33' EXIT

rdp_start O --size 1920x1080 --codec progressive
{
  rdp_lean_toml dev-rdp-progressive "$O_PORT" "$O_CERT" prog-pw "$O_USER"
} >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"
secret prog-pw dev-rdp-progressive "$O_PASSWORD"
pt_hold D dev-rdp-progressive 120000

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

flowing() { # the lean session has forwarded 60 frames, all of them Progressive
  curl -sS -k -o "$W/q.json" "$SALSA_URL/api/dev/sessions/$D_SID/stats" 2>/dev/null &&
    jq -e '.frames >= 60 and ((.gfx.codecs | keys) == ["progressive"]) and .video.class == "lean"' "$W/q.json" >/dev/null 2>&1
}
wait_for 20 flowing || fail "the lean Progressive session didn't forward 60 frames within 20 s: $(head -c 400 "$W/q.json")"

ticks() { # PID: its utime + stime, in clock ticks
  sed -E 's/.*\) //' "/proc/$1/stat" | awk '{ print $12 + $13 }'
}
displays() { # how many salsa frame and salsa encode processes session $D_SID has now
  local n=0
  display_of frame "$D_SID" >/dev/null 2>&1 && n=$((n + 1))
  display_of encode "$D_SID" >/dev/null 2>&1 && n=$((n + 1))
  echo "$n"
}
edge=$(tree_role edge | head -n 1)
[[ -n $edge ]] || fail "salsa serve has no edge child"
hz=$(getconf CLK_TCK)

keep_awake
stats_at s0 "$D_SID"
e0=$(ticks "$edge")
p0=$(ticks "$D_PROBE")
t0=$(stamp)
text=""
for line in "Salsa relays this desktop's own codec payloads to the browser," \
  "which decodes them itself; this line is typed at six" \
  "characters a second, while the wheel scrolls the terminal."; do
  text+="${line:0:59}"$'\n'
done
x11 O xdotool type --delay 166 "$text" &
TYPIST=$!
sleep 2
most=0
for _ in 1 2 3 4 5 6; do
  x11 O xdotool click --repeat 10 --delay 30 4
  x11 O xdotool click --repeat 10 --delay 30 5
  n=$(displays)
  ((n > most)) && most=$n
  sleep 4.4
done
wait "$TYPIST" || fail "xdotool type failed"
TYPIST=""
ms=$(ms_since "$t0")
stats_at s1 "$D_SID"
e1=$(ticks "$edge")
p1=$(ticks "$D_PROBE")
let_sleep

jq -n --slurpfile a "$W/s0.json" --slurpfile b "$W/s1.json" --argjson ms "$ms" --argjson most "$most" \
  --argjson edge "$(((e1 - e0) * 1000 / hz))" --argjson probe "$(((p1 - p0) * 1000 / hz))" '
  $a[0] as $x | $b[0] as $y |
  def r1: . * 10 | round / 10;
  {
    display_processes: $most,
    adapter_cpu_pct: (($y.cpu_ms - $x.cpu_ms) / $ms * 100 | r1),
    adapter_pss_mb: ($y.pss_kb / 1024 | r1),
    gateway_ms: $y.video.passthrough_ms,
    unacked_max: $y.gfx.unacked_max,
    fps: (($y.gfx.frames - $x.gfx.frames) * 1000 / $ms | r1),
    wire_kbps: (($y.gfx.wire_bytes - $x.gfx.wire_bytes) * 8 / $ms | r1),
    edge_cpu_pct: ($edge / $ms * 100 | r1),
    probe_cpu_pct: ($probe / $ms * 100 | r1),
    elapsed_ms: $ms
  }' >"$W/lean-office.json" || fail "the dev stats lack a field: $(head -c 600 "$W/s1.json")"
jq -e '[.display_processes, .adapter_cpu_pct, .adapter_pss_mb, .gateway_ms.p50, .gateway_ms.p95, .unacked_max, .fps]
    | all(type == "number")' "$W/lean-office.json" >/dev/null || fail "unexpected numbers: $(cat "$W/lean-office.json")"
jq -e '.video.class == "lean" and .video.frame == null and .video.encode == null and ((.gfx.codecs | keys) == ["progressive"])' \
  "$W/s1.json" >/dev/null || fail "the session isn't a lean Progressive one: $(jq -c '{video, codecs: .gfx.codecs}' "$W/s1.json" | head -c 600)"
cat "$W/lean-office.json"
