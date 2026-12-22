#!/usr/bin/env bash
# On WSS a desktop's control messages don't wait behind its video, black-box. A desktop like
# rate.sh's (a 1024 × 768 vnc testenv, here filled by ffplay's testsrc2: every picture changes, all
# over) is opened over V by `salsa-dev probe desktop`, which stands for a page: it sends
# VideoReceived (--video-received), is a person at the controls (--attend: every picture goes),
# sends a Ping every PING_MS ms (--ping-every-ms), and brings a key frame, a large access unit,
# every KEY_MS ms (its page goes away and back: --key-every-ms). It connects over WSS through the
# harness's link (tools/harness/link): LINK_KBPS kbit/s from the server, DELAY_MS each way, and a
# bottleneck buffer of QUEUE_MS, a person's slow line. (The probe's own --link-kbps can't show this:
# it stops reading, and pinging, while it plays the link, so its Pings never wait behind a picture.)
# Over the hold's last WINDOW_S seconds:
# - the Pings were answered at the 95th percentile within P95_MS: a Pong waits behind one chunk of
#   an access unit and the socket's few unsent bytes, then the line's own queue, not behind the rest
#   of a key frame (233 ms at the 95th percentile, 248 at most, measured 2026-12-13; the earlier
#   delivery, whole messages and 16 KiB unsent, 394 and 443);
# - the picture kept coming: at least MIN_FPS access units a second, the key frames among them.
set -euo pipefail
source "$REPO_ROOT/checks/45-v-watch-rungs-watchers-stills/lib.sh"
LINK="$REPO_ROOT/tools/harness/link"
export LINK_STATE_DIR="$W/link"
stop_line() {
  "$LINK" stop --all >/dev/null 2>&1 || true
  cleanup45
}
trap stop_line EXIT

LINK_KBPS=800
DELAY_MS=10
QUEUE_MS=20
HOLD_S=16
WINDOW_S=8
PING_MS=50
KEY_MS=2000
P95_MS=300
MIN_FPS=8

vnc_start V
# The whole screen moving, so that a key frame is a large access unit (tens of kilobytes, a good
# part of a second of the line), as a person's busy desktop's is.
env -u WAYLAND_DISPLAY -u XDG_SESSION_TYPE -u XAUTHORITY DISPLAY="$V_DISPLAY" SDL_VIDEODRIVER=x11 \
  ffplay -loglevel quiet -f lavfi -i testsrc2=size=1024x768:rate=30 -left 0 -top 0 -noborder \
  >/dev/null 2>&1 </dev/null &
VIDEO_PIDS+=("$!")
VIDEO_ENVS+=(V)
sleep 1
alive "$!" || fail "ffplay didn't start on testenv V"
video_toml dev-vnc "$V_PORT" >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"

port=${SALSA_SWP#wss://127.0.0.1:}
path=${port#*/}
port=${port%%/*}
"$LINK" start line --to "127.0.0.1:$port" --down "$LINK_KBPS" --delay "$DELAY_MS" \
  --queue "$QUEUE_MS" --json >"$W/link.json"
SALSA_SWP="wss://127.0.0.1:$(jq -r .port "$W/link.json")/$path"

name=control
hold_desktop "$name" dev-vnc $((HOLD_S * 1000)) --egress v --video-received \
  --attend 900,700,100 --ping-every-ms "$PING_MS" --key-every-ms "$KEY_MS" --transport wss
probe_done "$name" $((HOLD_S + 20)) || fail "the probe didn't end within $((HOLD_S + 20)) s"
jq -e --argjson k $((HOLD_S * 1000 / KEY_MS - 2)) '.error == null and .egress == "v"
  and .transport == "wss" and .video_received > 0 and .keys_asked >= $k and .keyframes >= $k' \
  "$W/$name.json" >/dev/null ||
  fail "the probe: $(head -c 600 "$W/$name.json") $(tail -c 400 "$W/$name.err")"

# The Pings sent in the hold's last WINDOW_S seconds (but its last one, whose Pongs may not have
# come), and the access units that came then.
jq -c --argjson w $((WINDOW_S * 1000)) --argjson hold $((HOLD_S * 1000)) '
  .keyframes as $keys
  | ([$hold, (.arrivals_ms | max)] | min) as $end
  | [.arrivals_ms[] | select(. >= $end - $w)] as $in
  | [.pongs_ms[] | select(.[0] >= $end - $w and .[0] < $end - 1000) | .[1]] | sort as $trips
  | {fps: (($in | length) / ($w / 1000)),
     pings: ($trips | length),
     p50: ($trips[(($trips | length) * 0.5 | floor)] // null),
     p95: ($trips[(($trips | length) * 0.95 | floor)] // null),
     max: ($trips | max),
     keyframes: $keys}' "$W/$name.json" >"$W/window.json"
seen=$(cat "$W/window.json")
jq -e --argjson n $((WINDOW_S * 1000 / PING_MS / 2)) --argjson p95 "$P95_MS" \
  --argjson f "$MIN_FPS" '.pings >= $n and .p95 <= $p95 and .fps >= $f' \
  "$W/window.json" >/dev/null ||
  fail "control waited behind the picture on a $LINK_KBPS kbit/s line: $seen"
echo "wss: $seen"
echo ok
