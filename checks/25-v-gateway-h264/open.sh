#!/usr/bin/env bash
# Gate 25: opening desktops over V, black-box, with `salsa-dev testenv vnc` and `salsa-dev probe
# desktop`.
# - With no egress and with --egress v: egress v, an AV1 codec string (`av01.0.`, its level, `M.08`), surface and
#   picture 1024x768, a first frame within 5 s, a key frame, one config, and refinements while
#   the desktop is idle (with a still picture on it that one key frame doesn't settle). `video
#   stream` is logged with the codec.
# - --egress rects: egress rects, no codec, frames, no key frames.
# - xrandr --fb 800x600 during a V session: a second config, of 800x600, with another key frame.
# - A 4096x2160 desktop: surface 4096x2160, picture 2048x1080.
# - The dev stats of a V session: the display processes' pids, key frames, and gateway samples.
set -euo pipefail
source "$REPO_ROOT/checks/25-v-gateway-h264/lib.sh"
trap cleanup25 EXIT

vnc_start A
vnc_start B --size 4096x2160
{
  video_toml dev-vnc "$A_PORT"
  video_toml dev-vnc-big "$B_PORT"
} >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"

# opened_v NAME: probe NAME opened a 1024x768 desktop over V, drew it, and closed with Close.
opened_v() {
  [[ $RC == 0 ]] || fail "$1: the probe exited $RC: $(tail -c 600 "$W/$1.err")"
  jq -e '.error == null and .egress == "v" and (.codec | test("^av01\\.0\\.[0-9]{2}M\\.08$"))
      and (.first_frame_ms | type == "number" and . <= 5000) and .surface == [1024, 768] and .picture == [1024, 768]
      and .frames >= 1 and .keyframes >= 1 and .epochs == 1 and .refines >= 1 and .cursor_shapes >= 1
      and .closed == "client_closed"' "$W/$1.json" >/dev/null ||
    fail "$1: $(cat "$W/$1.json") $(tail -c 400 "$W/$1.err")"
}

# A picture that a key frame alone doesn't settle. The idle desktop's own doesn't do: AV1's palette
# codes an xterm's text on its flat background exactly whatever the quantizer, and a picture shown
# as it is has nothing left to refine. A still frame of ffplay's testsrc2 (its gradients) has.
x11 A env SDL_VIDEODRIVER=x11 ffplay -loglevel quiet -f lavfi -i testsrc2=size=640x360:rate=1:duration=1 \
  -left 200 -top 150 >/dev/null 2>&1 </dev/null &
PICTURE=$!
sleep 3
alive "$PICTURE" || fail "ffplay didn't stay with its last frame on testenv A"

# The default is V; refinements come within a 3 s hold on an idle desktop.
desktop dflt dev-vnc --hold-ms 3000
opened_v dflt
desktop v1 dev-vnc --egress v --hold-ms 3000
opened_v v1
# The picture goes, and the xterm has the focus again (no window manager gives it back).
kill "$PICTURE" 2>/dev/null || true
wait "$PICTURE" 2>/dev/null || true
x11 A xdotool search --class XTerm windowfocus --sync >/dev/null 2>&1 ||
  fail "testenv A's xterm didn't take the focus back"
sleep 1
log_has 'video stream' 'codec="?av01\.0\.[0-9]{2}M\.08' 'width="?1024' 'height="?768' ||
  fail "no 'video stream' line with an av01 codec and 1024x768"

# Rects, as in gate 24.
desktop r1 dev-vnc --egress rects --hold-ms 1000
[[ $RC == 0 ]] || fail "r1: the probe exited $RC: $(tail -c 600 "$W/r1.err")"
jq -e '.error == null and .egress == "rects" and .codec == null and .picture == null and .keyframes == 0
    and .frames >= 1 and .surface == [1024, 768] and .closed == "client_closed"' "$W/r1.json" >/dev/null ||
  fail "r1: $(cat "$W/r1.json")"

# A resize during a V session: a second config, with a key frame.
hold_desktop R dev-vnc 8000 --egress v
display_pids R
# hold_desktop returns at Opened: the first key frame comes a moment later.
v_stats() {
  dev_stats "$R_SID" "$W/stats-r.json" &&
    jq -e --argjson f "$R_FRAME" --argjson e "$R_ENCODE" '.video.frame.pid == $f and .video.encode.pid == $e
      and (.video.encode.keyframes >= 1) and (.video.viewers.v == 1) and (.video.viewers.rects == 0)' \
      "$W/stats-r.json" >/dev/null
}
wait_for 5 v_stats || fail "the V session's dev stats: $(head -c 800 "$W/stats-r.json")"
x11 A xrandr --fb 800x600 >/dev/null 2>&1 || true # xrandr may print BadValue and still resize
probe_done R 30 || fail "the resize probe didn't end"
# Restored, and taken in by x11vnc before the next session connects: one that connects while it
# takes in the change can miss its NewFBSize.
x11vnc_sizes() { grep -cE 'check_xrandr_event: fb +WxH: 1024x768' "$A_DIR/x11vnc.log" || true; }
sizes=$(x11vnc_sizes)
x11 A xrandr --fb 1024x768 >/dev/null 2>&1 || true
restored() { (($(x11vnc_sizes) > sizes)); }
wait_for 10 restored || fail "x11vnc didn't take in xrandr --fb 1024x768 within 10 s"
jq -e '.error == null and .egress == "v" and .epochs == 2 and .surface == [800, 600] and .picture == [800, 600]
    and .keyframes >= 2 and .closed == "client_closed"' "$W/R.json" >/dev/null ||
  fail "after xrandr --fb 800x600: $(cat "$W/R.json")"

# Gateway latency samples, from a session that typed (each key is a new picture).
typed_stats() { # true once the typing session's stats show gateway samples
  curl -sS -k -o "$W/stats-g.json" "$SALSA_URL/api/dev/sessions/$G_SID/stats" 2>/dev/null &&
    jq -e '(.video.gateway_ms.n >= 1) and (.video.gateway_ms.p50 | type == "number") and (.video.encode.frames >= 2)
      and (.video.frame.pictures >= 2) and (.video.frame.memfd_kb >= 3072)' "$W/stats-g.json" >/dev/null 2>&1
}
hold_desktop G dev-vnc 8000 --egress v --type 'echo gateway-latency'
wait_for 6 typed_stats || fail "after typing over V, the dev stats: $(head -c 800 "$W/stats-g.json" 2>/dev/null)"
probe_done G 20 || fail "the typing probe didn't end"

# A desktop larger than V's largest picture: scaled by 2 to fit 3840x2160.
desktop big dev-vnc-big --egress v --hold-ms 2000
[[ $RC == 0 ]] || fail "big: the probe exited $RC: $(tail -c 600 "$W/big.err")"
jq -e '.error == null and .egress == "v" and .surface == [4096, 2160] and .picture == [2048, 1080]
    and .frames >= 1 and .keyframes >= 1 and .closed == "client_closed"' "$W/big.json" >/dev/null ||
  fail "a 4096x2160 desktop over V: $(cat "$W/big.json")"
log_has 'video stream' 'width="?4096' 'height="?2160' 'picture_width="?2048' 'picture_height="?1080' ||
  fail "no 'video stream' line for 4096x2160 with a 2048x1080 picture"
echo ok
