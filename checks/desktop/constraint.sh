#!/usr/bin/env bash
# V under constraint: fewer pictures, then a smaller one, black-box. A 1024 × 768 vnc testenv filled
# by ffplay's testsrc2 (every picture changes, all over) is opened over V by `salsa-dev probe
# desktop`, which stands for a page: it sends VideoReceived and says so in its Hello
# (--video-received), is a person at the controls (--attend: every picture goes), and reads at most
# LINK_KBPS kbit/s (--link-kbps), a link where the native rung's CBR codes each picture near its top
# QP, until LIFT_MS after the first frame (--link-lifts-ms). Over WSS.
# At OPEN_READ_S seconds from the open (V's first second on a slow link: the window holds a page
# that answers from its first access unit, where the open's first second queued 300-700 KB, ~8-19 s
# of the link, before its first VideoReceived came): the rate control knows the page answers, and
# the queue delay of the last 5 s of arrivals (the dev stats' window: from 5 s on) is at most
# OPEN_QUEUE_MS at the 95th percentile. Read at 6 s, the window takes in the open's first seconds as
# well: 140-165 ms over WSS, 179-219 over WebTransport.
# At SLOW_S seconds, still on the slow link (the dev stats):
# - `salsa encode`'s native rung took the two steps down, 15 a second, then the halved picture at
#   15, and none back up;
# - the probe's stream went to a 512 × 384 picture (a new VideoConfig);
# - over the WINDOW_S seconds before, the picture kept coming: at least MIN_FPS access units a
#   second, none more than GAP_MS after the one before.
# Near the hold's end, LIFTED_S seconds after the link lifted:
# - the probe's stream came back to the 1024 × 768 picture after the halved one, and the stats'
#   native rung is no longer halved.
# Then the same page over WebTransport for OPEN_S seconds, from its open on a fresh server (its
# queue sits in the page's receive buffer, which quinn's path doesn't show; the rate control waits a
# second to count it). At OPEN_READ_S, as over WSS, and again at OPEN_S - 1 (the last 5 s), the
# target came down and the queue delay is at most OPEN_QUEUE_MS at the 95th percentile; and over the
# OPEN_WINDOW_S seconds before OPEN_S - 2, the picture kept coming (MIN_FPS).
set -euo pipefail
source "$REPO_ROOT/checks/45-v-watch-rungs-watchers-stills/lib.sh"
trap cleanup45 EXIT

LINK_KBPS=300
LIFT_MS=30000
SLOW_S=28
LIFTED_S=16
HOLD_S=$((LIFT_MS / 1000 + LIFTED_S))
WINDOW_S=6
MIN_FPS=8
GAP_MS=600
OPEN_S=30
OPEN_READ_S=10
OPEN_QUEUE_MS=200
OPEN_WINDOW_S=5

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

name=constraint
hold_desktop "$name" dev-vnc $((HOLD_S * 1000)) --egress v --video-received \
  --link-kbps "$LINK_KBPS" --link-lifts-ms "$LIFT_MS" --attend 900,700,100 --transport wss
t0=$(mono_ms)
while (($(mono_ms) - t0 < OPEN_READ_S * 1000)); do sleep 0.2; done
dev_stats "$constraint_SID" "$W/opened.json"
rate=$(jq -c '.video.rungs.native.rate' "$W/opened.json")
jq -e --argjson q "$OPEN_QUEUE_MS" '.video.rungs.native.rate
  | .answers == true and .queue_ms.n > 0 and .queue_ms.p95 <= $q' "$W/opened.json" >/dev/null ||
  fail "over WSS a $LINK_KBPS kbit/s page's queue wasn't short from its open: rate $rate"
echo "wss open: rate $rate"
while (($(mono_ms) - t0 < SLOW_S * 1000)); do sleep 0.2; done
dev_stats "$constraint_SID" "$W/slow.json"
slow=$(jq -c '.video.encode.rungs.native | {rate, qp, picture, constraint}' "$W/slow.json")
jq -e '.video.encode.rungs.native.constraint
  | .fps == 15 and .halved == true and .downs == 2 and .ups == 0' "$W/slow.json" >/dev/null ||
  fail "a $LINK_KBPS kbit/s link didn't bring fewer pictures, then a smaller one: encoder $slow"
while (($(mono_ms) - t0 < (HOLD_S - 2) * 1000)); do sleep 0.2; done
dev_stats "$constraint_SID" "$W/lifted.json"
lifted=$(jq -c '.video.encode.rungs.native | {rate, qp, picture, constraint}' "$W/lifted.json")
probe_done "$name" $((HOLD_S + 20)) || fail "the probe didn't end within $((HOLD_S + 20)) s"
jq -e '.error == null and .egress == "v" and .video_received > 0' "$W/$name.json" >/dev/null ||
  fail "the probe: $(head -c 600 "$W/$name.json") $(tail -c 400 "$W/$name.err")"

# The probe's arrivals over the WINDOW_S seconds before SLOW_S (they count from the first frame,
# which comes after the hold's start), and the stream's sizes.
jq -c --argjson end $((SLOW_S * 1000 - 1000)) --argjson w $((WINDOW_S * 1000)) '
  [.arrivals_ms[] | select(. >= $end - $w and . < $end)] as $in
  | [.sizes[] | select(.via == "video") | [.width, .height]] as $sizes
  | {fps: (($in | length) / ($w / 1000)),
     gap: ([range(1; $in | length) as $i | $in[$i] - $in[$i - 1]] | max // 0),
     sizes: $sizes,
     halved: ($sizes | index([[512, 384]])),
     back: ($sizes | (index([[512, 384]]) // 99) < (rindex([[1024, 768]]) // -1))}' \
  "$W/$name.json" >"$W/window.json"
seen=$(cat "$W/window.json")
jq -e '.halved != null' "$W/window.json" >/dev/null ||
  fail "the stream never went to a 512 x 384 picture: $seen, encoder $slow"
jq -e --argjson f "$MIN_FPS" --argjson g "$GAP_MS" '.fps >= $f and .gap <= $g' \
  "$W/window.json" >/dev/null ||
  fail "the picture didn't keep coming under constraint: $seen, encoder $slow"

jq -e '.back' "$W/window.json" >/dev/null &&
  jq -e '.video.encode.rungs.native.constraint.halved == false' "$W/lifted.json" >/dev/null ||
  fail "the full picture didn't come back once the link lifted: $seen, encoder $lifted"
echo "constraint: $seen, encoder slow $slow, lifted $lifted"

# A fresh server: a person's first open, with nothing of the WSS run's.
salsa_stop
salsa_start --config "$W/salsa.toml"
name=open_wt
hold_desktop "$name" dev-vnc $((OPEN_S * 1000)) --egress v --video-received \
  --link-kbps "$LINK_KBPS" --attend 900,700,100 --transport webtransport
t0=$(mono_ms)
for at in "$OPEN_READ_S" $((OPEN_S - 1)); do
  while (($(mono_ms) - t0 < at * 1000)); do sleep 0.2; done
  dev_stats "$open_wt_SID" "$W/open.json"
  rate=$(jq -c '.video.rungs.native.rate' "$W/open.json")
  jq -e --argjson q "$OPEN_QUEUE_MS" '.video.rungs.native.rate
    | .answers == true and .decreases >= 1 and .queue_ms.n > 0 and .queue_ms.p95 <= $q' \
    "$W/open.json" >/dev/null ||
    fail "over WebTransport a $LINK_KBPS kbit/s page's queue wasn't short at $at s from its open: rate $rate"
  echo "webtransport at $at s: rate $rate"
done
probe_done "$name" $((OPEN_S + 20)) || fail "the WebTransport probe didn't end within $((OPEN_S + 20)) s"
jq -e '.error == null and .egress == "v" and .video_received > 0' "$W/$name.json" >/dev/null ||
  fail "the WebTransport probe: $(head -c 600 "$W/$name.json") $(tail -c 400 "$W/$name.err")"
jq -c --argjson end $(((OPEN_S - 2) * 1000)) --argjson w $((OPEN_WINDOW_S * 1000)) '
  [.arrivals_ms[] | select(. >= $end - $w and . < $end)] as $in
  | {fps: (($in | length) / ($w / 1000)), last_ms: (.arrivals_ms | max)}' "$W/$name.json" >"$W/open-window.json"
opened=$(cat "$W/open-window.json")
jq -e --argjson f "$MIN_FPS" '.fps >= $f' "$W/open-window.json" >/dev/null ||
  fail "over WebTransport the picture didn't keep coming from the open: $opened, rate $rate"
echo "webtransport open: rate $rate, $opened"
echo ok
