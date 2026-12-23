#!/usr/bin/env bash
# L1T3 on V's watch rung, black-box, in --dev, on a 1024x768 vnc testenv playing ffplay's testsrc2
# (every picture changes). An opener over V; watcher A over WebTransport on a fast link, and watcher
# L over WebTransport on a link that carries the base layer and part of the middle one (probe watch
# --link-kbps, with a 64 KiB QUIC receive window: the edge's queue to it is a slow link's).
# - A gets three temporal layers, told apart by each temporal unit's layer (AV1's temporal id,
#   which probe watch logs as `layer`: 0 for the base layer, 1 for the middle one, 2 for the top
#   one), in L1T3's order: a quarter of the access units each base and middle, half top.
# - L's link is set from what A gets: the base layer's rate and 40% of the middle one's. The edge
#   misses L's top layer and then its middle one (the dev stats count them), and its picture
#   keeps moving: it stays live (no still but its join's, no second key frame), and gets the base
#   layer's frames, decoded with no error.
set -euo pipefail
source "$REPO_ROOT/checks/45-v-watch-rungs-watchers-stills/lib.sh"
trap cleanup45 EXIT

vnc_start D
v_env "$(video_toml dev-vnc "$D_PORT")"
video_on D
opener O dev-vnc 40000

steps "$W/a.script" \
  '{"wait_key": 1, "timeout_ms": 10000}' \
  '{"wait_video": 150, "timeout_ms": 20000}' \
  "{\"wait_file\": \"$W/end.cue\", \"timeout_ms\": 60000}" \
  '{"close": true}'
watcher A "$O_SID" "$W/a.script" --decode --transport webtransport
wait_for 30 ev A '[.[] | select(.type == "VideoFrame")] | length >= 150' || fail "A got too few frames: $(evs A)"

# --- A: three layers, and what each carries ---------------------------------------------------------
frames_of A >"$W/a.frames"
# From its first key frame: base, top, middle, top, ...
jq -e '
  (map(.key) | index(true)) as $k | .[$k:] as $f
  | [range(0; $f | length) | select($f[.].layer != ([0, 2, 1, 2][. % 4]))] | length == 0' \
  "$W/a.frames" >/dev/null || fail "A's frames aren't three layers: $(jq -c 'map([.frame, .layer])' "$W/a.frames" | head -c 1500)"
# Each layer's rate in kbit/s, over A's frames after the first 30 (the key frame's settling).
rates=$(jq -c '
  .[30:] as $f | (($f[-1].at_ms - $f[0].at_ms) / 1000) as $s
  | [0, 1, 2] | map(. as $r | ([$f[] | select(.layer == $r) | .bytes] | add) * 8 / 1000 / $s)' \
  "$W/a.frames")
LINK_KBPS=$(jq -n --argjson r "$rates" '$r[0] + 0.4 * $r[1] | ceil')
echo "ok: A got three layers at $rates kbit/s (base, middle, top); L's link: $LINK_KBPS kbit/s"

# --- L: misses the top layer, then the middle one, and its picture keeps moving --------------------
steps "$W/l.script" \
  '{"wait_key": 1, "timeout_ms": 10000}' \
  '{"sleep_ms": 15000}' \
  "{\"wait_file\": \"$W/end.cue\", \"timeout_ms\": 30000}" \
  '{"close": true}'
watcher L "$O_SID" "$W/l.script" --decode --transport webtransport --rcvbuf 65536 --link-kbps "$LINK_KBPS"
wait_for 40 ev L '[.[] | select(.type == "Step" and .step.sleep_ms != null)] | length >= 1' ||
  fail "L's 15 s didn't end: $(evs L)"
L_NUM=$(jq -rs 'map(select(.type == "Watchers")) | last | .you' "$W/L/events.jsonl")
dev_stats "$O_SID" "$W/stats.json"
cue end
for n in A L; do pw_done "$n" 30 || fail "watcher $n ended with $RC: $(tail -c 600 "$W/$n.err")"; done

jq -e --argjson n "$L_NUM" '.video.slots[] | select(.number == $n)
    | .rung == "watch" and .state == "live" and .dropped_middle >= 5 and .dropped > .dropped_middle' \
  "$W/stats.json" >/dev/null ||
  fail "L missed no middle layer, or fell behind: $(jq -c .video.slots "$W/stats.json" | head -c 800)"
frames_of L >"$W/l.frames"
jq -s -e '[.[] | select(.type == "Still" and .reason != "join")] | length == 0' "$W/L/events.jsonl" >/dev/null ||
  fail "L was sent a still past its join's: it fell behind"
# One key frame (no rejoin); the base layer's frames all the way, at least 6 a second over the
# last 10 s (the base layer is 7.5); and fewer middle-layer ones than base-layer ones.
jq -e '
  ([.[] | select(.key)] | length) == 1
  and (.[-1].t_ms as $end | [.[] | select(.t_ms >= $end - 10000)] | length) >= 60
  and ([.[] | select(.layer == 1)] | length) < ([.[] | select(.layer == 0)] | length)' \
  "$W/l.frames" >/dev/null ||
  fail "L's picture didn't keep moving on the base layer: $(jq -c 'map([.frame, .layer, .t_ms])' "$W/l.frames" | head -c 1500)"
echo "ok: L missed $(jq --argjson n "$L_NUM" '.video.slots[] | select(.number == $n) | .dropped_middle' "$W/stats.json") middle-layer access units and got $(jq 'length' "$W/l.frames") frames ($(jq -c 'group_by(.layer) | map({(.[0].layer | tostring): length}) | add' "$W/l.frames"))"

# --- Every watcher decoded every frame it got -------------------------------------------------------
for n in A L; do
  jq_at "$W/$n/video.json" '.decode_errors == 0 and .decoded == .frames' ||
    fail "watcher $n's decode: $(cat "$W/$n/video.json")"
done
probe_done O 90 || fail "the opener didn't end"
jq_at "$W/O.json" '.error == null' || fail "the opener: $(head -c 800 "$W/O.json")"
echo "ok: A and L decoded every frame they got"
