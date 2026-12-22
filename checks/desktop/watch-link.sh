#!/usr/bin/env bash
# A watcher's drops from their link, black-box, in --dev, on a 1024x768 vnc testenv playing ffplay's
# testsrc2 (every picture changes). An opener over V; watcher A over WebTransport on a fast link,
# and watcher L over WebTransport on a link that carries the watch rung's base and middle layers and
# a third of its top one (probe watch --link-kbps, with a 64 KiB QUIC receive window), answering
# each frame with its VideoReceived as a page does.
# - L's arrivals, not the edge's queue to it, take its top layer away: the dev stats count the
#   misses its link made (video.slots[].link.dropped) as most of its misses, and its link takes
#   two layers or fewer. Its queue stays short (the queue delay its arrivals measure), and its
#   picture keeps moving: it stays live (no still but its join's, one key frame), gets frames all
#   the way at the base and middle layers' rate, and decodes every one.
# - A, beside it, misses nothing and decodes every frame; the opener's picture goes on.
set -euo pipefail
source "$REPO_ROOT/checks/45-v-watch-rungs-watchers-stills/lib.sh"
trap cleanup45 EXIT

vnc_start D
v_env "$(video_toml dev-vnc "$D_PORT")"
video_on D
opener O dev-vnc 45000

steps "$W/a.script" \
  '{"wait_key": 1, "timeout_ms": 10000}' \
  '{"wait_video": 150, "timeout_ms": 20000}' \
  "{\"wait_file\": \"$W/end.cue\", \"timeout_ms\": 60000}" \
  '{"close": true}'
watcher A "$O_SID" "$W/a.script" --decode --transport webtransport
wait_for 30 ev A '[.[] | select(.type == "VideoFrame")] | length >= 150' || fail "A got too few frames: $(evs A)"

# --- What each layer carries, from what A gets ----------------------------------------------------
frames_of A >"$W/a.frames"
# Each layer's rate in kbit/s (base, middle, top: OpenH264's nal_ref_idc 3, 1, 0), over A's frames
# after the first 30 (the key frame's settling).
rates=$(jq -c '
  .[30:] as $f | (($f[-1].at_ms - $f[0].at_ms) / 1000) as $s
  | [3, 1, 0] | map(. as $r | ([$f[] | select(.ref_idc == $r) | .bytes] | add) * 8 / 1000 / $s)' \
  "$W/a.frames")
LINK_KBPS=$(jq -n --argjson r "$rates" '$r[0] + $r[1] + $r[2] / 3 | ceil')
echo "ok: the watch rung's layers at $rates kbit/s (base, middle, top); L's link: $LINK_KBPS kbit/s"

# --- L: its link takes the top layer away, its queue stays short, its picture keeps moving ---------
steps "$W/l.script" \
  '{"wait_key": 1, "timeout_ms": 10000}' \
  '{"sleep_ms": 20000}' \
  "{\"wait_file\": \"$W/end.cue\", \"timeout_ms\": 30000}" \
  '{"close": true}'
watcher L "$O_SID" "$W/l.script" --decode --transport webtransport --rcvbuf 65536 \
  --link-kbps "$LINK_KBPS" --video-received
wait_for 40 ev L '[.[] | select(.type == "Step" and .step.sleep_ms != null)] | length >= 1' ||
  fail "L's 20 s didn't end: $(evs L)"
L_NUM=$(jq -rs 'map(select(.type == "Watchers")) | last | .you' "$W/L/events.jsonl")
A_NUM=$(jq -rs 'map(select(.type == "Watchers")) | last | .you' "$W/A/events.jsonl")
dev_stats "$O_SID" "$W/stats.json"
cue end
for n in A L; do pw_done "$n" 30 || fail "watcher $n ended with $RC: $(tail -c 600 "$W/$n.err")"; done

slot_of() { jq -c --argjson n "$1" '.video.slots[] | select(.number == $n)' "$W/stats.json"; }
L_SLOT=$(slot_of "$L_NUM")
echo "L's slot: $L_SLOT"
# Most of what L missed, its link made it miss: the top layer, with no queue at the edge behind it.
jq -e '.rung == "watch" and .state == "live" and .link.dropped >= 50
    and .link.dropped * 4 >= .dropped * 3 and .link.layers <= 2' <<<"$L_SLOT" >/dev/null ||
  fail "L's link didn't take its top layer away (or the edge's queue did, or it fell behind): $L_SLOT"
# A short queue: the queue delay of its arrivals over the last 5 s.
jq -e '.link.queue_ms.n >= 30 and .link.queue_ms.p95 <= 150' <<<"$L_SLOT" >/dev/null ||
  fail "L's queue wasn't short: $(jq -c .link <<<"$L_SLOT")"
frames_of L >"$W/l.frames"
jq -s -e '[.[] | select(.type == "Still" and .reason != "join")] | length == 0' "$W/L/events.jsonl" >/dev/null ||
  fail "L was sent a still past its join's: it fell behind"
# One key frame (no rejoin); at least 12 frames a second over the last 15 s (the base and middle
# layers are 15); fewer top-layer frames than base-layer ones.
jq -e '
  ([.[] | select(.key)] | length) == 1
  and (.[-1].t_ms as $end | [.[] | select(.t_ms >= $end - 15000)] | length) >= 180
  and ([.[] | select(.ref_idc == 0)] | length) < ([.[] | select(.ref_idc == 3)] | length)' \
  "$W/l.frames" >/dev/null ||
  fail "L's picture didn't keep moving: $(jq -c 'map([.frame, .ref_idc, .t_ms])' "$W/l.frames" | head -c 1500)"
echo "ok: L's link took $(jq .link.dropped <<<"$L_SLOT") access units away ($(jq .dropped <<<"$L_SLOT") missed in all), its queue delay's p95 $(jq .link.queue_ms.p95 <<<"$L_SLOT") ms; it got $(jq 'length' "$W/l.frames") frames ($(jq -c 'group_by(.ref_idc) | map({(.[0].ref_idc | tostring): length}) | add' "$W/l.frames"))"

# --- A missed nothing; every watcher decoded every frame it got; the opener went on ---------------
jq -e '.dropped == 0 and .state == "live"' <<<"$(slot_of "$A_NUM")" >/dev/null ||
  fail "A missed access units beside L: $(slot_of "$A_NUM")"
for n in A L; do
  jq_at "$W/$n/video.json" '.decode_errors == 0 and .decoded == .frames' ||
    fail "watcher $n's decode: $(cat "$W/$n/video.json")"
done
probe_done O 90 || fail "the opener didn't end"
jq_at "$W/O.json" '.error == null and .frames >= 600' || fail "the opener: $(head -c 800 "$W/O.json")"
echo "ok: A missed nothing, A and L decoded every frame they got, the opener got $(jq .frames "$W/O.json") frames"
