#!/usr/bin/env bash
# V's encoder's low-delay CBR: on a slow line a key frame doesn't hold the picture, black-box. A
# desktop like wss-control.sh's (a 1024 × 768 vnc testenv filled by ffplay's testsrc2: every picture
# changes, all over) is opened over V by `salsa-dev probe desktop`, which stands for a page: it
# sends VideoReceived (--video-received), is a person at the controls (--attend: every picture
# goes), and brings a key frame every KEY_MS ms (its page goes away and back: --key-every-ms), as a
# resume does. It connects over WSS through the harness's link (tools/harness/link): LINK_KBPS
# kbit/s from the server, DELAY_MS each way, a bottleneck buffer of QUEUE_MS. Once the rate control
# has had SETTLE_S seconds to find the line (its target is under gate 25's rule of 3 Mbit/s for the
# picture, so `salsa encode`'s low-delay CBR picks the QP):
# - the dev stats show the CBR's QP for the native rung's last access unit;
# - each key frame that came after SETTLE_S is at most KEY_MAX_MS of the line (the CBR's target is a
#   quarter second of the edge's rate; OpenH264's own rate control made them 3 to 4 times that);
# - over the hold's last WINDOW_S seconds the picture kept coming: at least MIN_FPS access units a
#   second, none more than GAP_MS after the one before, key frames and all.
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
HOLD_S=20
SETTLE_S=8
WINDOW_S=10
KEY_MS=2000
KEY_MAX_MS=600
MIN_FPS=8
GAP_MS=600

vnc_start V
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

name=cbr
hold_desktop "$name" dev-vnc $((HOLD_S * 1000)) --egress v --video-received \
  --attend 900,700,100 --key-every-ms "$KEY_MS" --transport wss
t0=$(mono_ms)
while (($(mono_ms) - t0 < (HOLD_S - 2) * 1000)); do sleep 0.2; done
dev_stats "$cbr_SID" "$W/stats.json"
probe_done "$name" $((HOLD_S + 20)) || fail "the probe didn't end within $((HOLD_S + 20)) s"
jq -e --argjson k $(((HOLD_S - SETTLE_S) * 1000 / KEY_MS - 2)) '.error == null and .egress == "v"
  and .transport == "wss" and .video_received > 0 and .keys_asked >= $k' \
  "$W/$name.json" >/dev/null ||
  fail "the probe: $(head -c 600 "$W/$name.json") $(tail -c 400 "$W/$name.err")"

encode=$(jq -c '.video.encode.rungs.native | {bitrate, rate, qp, keyframes}' "$W/stats.json")
jq -e '.video.encode.rungs.native | .qp != null and .rate != null and .rate < 3000000' \
  "$W/stats.json" >/dev/null ||
  fail "the CBR doesn't pick the native rung's QP on a $LINK_KBPS kbit/s line: encoder $encode"

# The key frames after the settling, and the access units of the hold's last WINDOW_S seconds.
jq -c --argjson settle $((SETTLE_S * 1000)) --argjson w $((WINDOW_S * 1000)) \
  --argjson hold $((HOLD_S * 1000)) --argjson bpms $((LINK_KBPS / 8)) '
  ([$hold, (.arrivals_ms | max)] | min) as $end
  | [.arrivals_ms[] | select(. >= $end - $w)] as $in
  | [.key_frames[] | select(.at_ms >= $settle)] as $keys
  | {keys: ($keys | length),
     key_ms: ([$keys[] | .bytes / $bpms | floor] | sort),
     fps: (($in | length) / ($w / 1000)),
     gap: ([range(1; $in | length) as $i | $in[$i] - $in[$i - 1]] | max // 0)}' \
  "$W/$name.json" >"$W/window.json"
seen=$(cat "$W/window.json")
jq -e --argjson k $(((HOLD_S - SETTLE_S) * 1000 / KEY_MS - 2)) --argjson max "$KEY_MAX_MS" \
  '.keys >= $k and (.key_ms | max) <= $max' "$W/window.json" >/dev/null ||
  fail "key frames held a $LINK_KBPS kbit/s line too long (ms of it each): $seen, encoder $encode"
jq -e --argjson f "$MIN_FPS" --argjson g "$GAP_MS" '.fps >= $f and .gap <= $g' \
  "$W/window.json" >/dev/null ||
  fail "the picture didn't keep coming through its key frames: $seen, encoder $encode"
echo "cbr: $seen, encoder $encode"
echo ok
