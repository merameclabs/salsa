#!/usr/bin/env bash
# V paced to the viewer's link, black-box, on each transport. A 1024 × 768 vnc testenv shows
# ffplay's testsrc2 (640 × 360, 30 fps: every picture changes), and a person's desktop session is
# opened over V by `salsa-dev probe desktop`, which stands for the page: it sends each VideoFrame's
# VideoReceived as it arrives (--video-received), reads at most LINK_KBPS kbit/s (--link-kbps: the
# connection's buffers fill, megabytes of them on loopback, as a path's bloated buffer does), and is
# a person at the controls (--attend: every picture goes, unpaced). After SETTLE_S seconds the dev
# stats are read, and the session is held to HOLD_S. On WSS, then on WebTransport:
# - the rate control lowered the native rung: `salsa encode`'s native bitrate and the target it was
#   told are at most the link's rate, after at least one decrease;
# - the queue delay its arrivals show over the last 5 s is at most QUEUE_MS at the 95th percentile;
# - the probe had at least MIN_FPS access units a second over the last WINDOW_S seconds of the
#   hold, none more than GAP_MS after the one before;
# and WSS as smooth as WebTransport: WSS's access units a second over the window at least 3/4 of
# WebTransport's.
# Then a person who only watches, on WSS: no input (a video keeps every picture, and only text is
# paced). The link reads SLOW_KBPS kbit/s, and lifts (--link-lifts-ms) LIFT_MS after the first
# frame. LIFT_SETTLE_S seconds after the start:
# - the slow link brought the target down at least once;
# - the encoder's bitrate grew back to at least GROWN_BPS (the window's hold ended, and the target
#   isn't capped by the half of it a paced encoder makes);
# - the probe had at least MIN_FPS access units a second over the last WINDOW_S seconds, none more
#   than GAP_MS after the one before: the picture didn't freeze.
set -euo pipefail
source "$REPO_ROOT/checks/45-v-watch-rungs-watchers-stills/lib.sh"
trap cleanup45 EXIT

LINK_KBPS=800
SETTLE_S=12
HOLD_S=16
WINDOW_S=8
QUEUE_MS=200
MIN_FPS=8
GAP_MS=600
SLOW_KBPS=300
LIFT_MS=10000
LIFT_SETTLE_S=26
LIFT_HOLD_S=28
GROWN_BPS=1500000

vnc_start V
video_on V
video_toml dev-vnc "$V_PORT" >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"

# The window: the access units that arrived in the hold's last WINDOW_S seconds, of HOLD_MS
# (the arrivals count from the first frame, which the hold's start is before).
window() { # NAME HOLD_MS
  jq -c --argjson w $((WINDOW_S * 1000)) --argjson hold "$2" '.arrivals_ms as $a
    | ([$hold, ($a | max)] | min) as $end
    | [$a[] | select(. >= $end - $w)] as $in
    | {fps: (($in | length) / ($w / 1000)),
       gap: ([range(1; $in | length) as $i | $in[$i] - $in[$i - 1]] | max // 0),
       last_ms: ($a | max)}' \
    "$W/$1.json" >"$W/$1-window.json"
}

run() { # TRANSPORT
  local t=$1 name="link_$1" t0
  hold_desktop "$name" dev-vnc $((HOLD_S * 1000)) --egress v --video-received \
    --link-kbps "$LINK_KBPS" --attend 900,700,100 --transport "$t"
  local sid_var="${name}_SID"
  t0=$(mono_ms)
  while (($(mono_ms) - t0 < SETTLE_S * 1000)); do sleep 0.2; done
  dev_stats "${!sid_var}" "$W/$name-stats.json"
  probe_done "$name" $((HOLD_S + 20)) || fail "the $t probe didn't end within $((HOLD_S + 20)) s"
  jq -e '.error == null and .egress == "v" and .video_received > 0' "$W/$name.json" >/dev/null ||
    fail "the $t probe: $(head -c 600 "$W/$name.json") $(tail -c 400 "$W/$name.err")"
  local rate encode
  rate=$(jq -c '.video.rungs.native.rate' "$W/$name-stats.json")
  encode=$(jq -c '.video.encode.rungs.native | {bitrate, rate}' "$W/$name-stats.json")
  jq -e --argjson link $((LINK_KBPS * 1000)) --argjson q "$QUEUE_MS" '
    .video.rungs.native.rate as $r | .video.encode.rungs.native as $e
    | $r.decreases >= 1 and $r.told_bps != null and $r.told_bps <= $link
      and $e.bitrate <= $link and $r.queue_ms.n > 0 and $r.queue_ms.p95 <= $q' \
    "$W/$name-stats.json" >/dev/null ||
    fail "$t: the native rung isn't paced to a $LINK_KBPS kbit/s link: rate $rate, encoder $encode"
  window "$name" $((HOLD_S * 1000))
  jq -e --argjson f "$MIN_FPS" --argjson g "$GAP_MS" '.fps >= $f and .gap <= $g' \
    "$W/$name-window.json" >/dev/null ||
    fail "$t: the picture wasn't smooth over the last $WINDOW_S s: $(cat "$W/$name-window.json"), rate $rate"
  echo "$t: rate $rate, encoder $encode, window $(cat "$W/$name-window.json")"
}

lifted() {
  local name=lift_wss t0
  hold_desktop "$name" dev-vnc $((LIFT_HOLD_S * 1000)) --egress v --video-received \
    --link-kbps "$SLOW_KBPS" --link-lifts-ms "$LIFT_MS" --transport wss
  t0=$(mono_ms)
  while (($(mono_ms) - t0 < LIFT_SETTLE_S * 1000)); do sleep 0.2; done
  dev_stats "$lift_wss_SID" "$W/$name-stats.json"
  probe_done "$name" $((LIFT_HOLD_S + 20)) || fail "the lift probe didn't end within $((LIFT_HOLD_S + 20)) s"
  jq -e '.error == null and .egress == "v" and .video_received > 0' "$W/$name.json" >/dev/null ||
    fail "the lift probe: $(head -c 600 "$W/$name.json") $(tail -c 400 "$W/$name.err")"
  local rate encode
  rate=$(jq -c '.video.rungs.native.rate' "$W/$name-stats.json")
  encode=$(jq -c '.video.encode.rungs.native | {bitrate, held, frames, rate}' "$W/$name-stats.json")
  jq -e '.video.rungs.native.rate.decreases >= 1' "$W/$name-stats.json" >/dev/null ||
    fail "a $SLOW_KBPS kbit/s link didn't bring the target down: rate $rate, encoder $encode"
  jq -e --argjson b "$GROWN_BPS" '.video.encode.rungs.native.bitrate >= $b' \
    "$W/$name-stats.json" >/dev/null ||
    fail "the bitrate didn't grow back once the link lifted (no input): rate $rate, encoder $encode"
  # The stats were read LIFT_SETTLE_S after the start: the window ends there, or at the last arrival.
  window "$name" $((LIFT_SETTLE_S * 1000))
  jq -e --argjson f "$MIN_FPS" --argjson g "$GAP_MS" '.fps >= $f and .gap <= $g' \
    "$W/$name-window.json" >/dev/null ||
    fail "the picture froze after a $SLOW_KBPS kbit/s link (no input): $(cat "$W/$name-window.json"), rate $rate, encoder $encode"
  echo "lifted: rate $rate, encoder $encode, window $(cat "$W/$name-window.json")"
}

run wss
run webtransport
jq -en --slurpfile w "$W/link_wss-window.json" --slurpfile q "$W/link_webtransport-window.json" \
  '$w[0].fps >= 0.75 * $q[0].fps' >/dev/null ||
  fail "WSS not as smooth as WebTransport: $(cat "$W/link_wss-window.json") against $(cat "$W/link_webtransport-window.json")"
lifted
echo ok
