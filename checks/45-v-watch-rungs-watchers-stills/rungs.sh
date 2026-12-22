#!/usr/bin/env bash
# Gate 45: the native and watch rungs, black-box, in --dev, on a 2560x1440 vnc testenv playing
# ffplay's testsrc2.
# - The opener over V gets the native rung: 2560x1440, one key frame for the whole session, no
#   droppable access unit, while three watchers join one after another.
# - The watch rung: 1280x720 in three temporal layers (L1T3).
# - Each watcher gets a Still (join, a JPEG fitted into 1280x720) before the watch rung's
#   VideoConfig (picture 1280x720) and its key frame; it decodes every frame; at least 40% of its
#   frames are droppable (the top layer: half the frames under L1T3, as under L1T2).
# - The dev stats: native wanted at full with one slot; watch wanted at full with three.
# - A watcher over WebTransport gets the same.
# - Once every watcher has gone the watch rung is held, and 10 s later stopped.
set -euo pipefail
source "$REPO_ROOT/checks/45-v-watch-rungs-watchers-stills/lib.sh"
trap cleanup45 EXIT

vnc_start A --size 2560x1440
v_env "$(video_toml dev-vnc "$A_PORT")"
video_on A
opener O dev-vnc 90000
wait_for 10 rung "$O_SID" native '.wanted == true and .level == "full" and .slots == 1' ||
  fail "the opener's native rung: $(jq -c .video.rungs "$W/rung.json" 2>/dev/null | head -c 600)"
# A joiner's still needs a picture in salsa frame (with none, nothing waits), as rdp.sh waits for.
# Without this, W1 can join before the 2560x1440 session's first frame is composed, and is then
# owed no still: on a slow machine it did, 49 ms before the session's first access unit.
composed() { dev_stats "$O_SID" "$W/f.json" && jq_at "$W/f.json" '.video.frame_done != null'; }
wait_for 15 composed || fail "salsa frame composed nothing of the session: $(jq -c .video "$W/f.json" | head -c 600)"

# --- 1. Three watchers, one after another; then one over WebTransport ----------------------------
steps "$W/w.script" \
  '{"wait_key": 1, "timeout_ms": 10000}' \
  '{"wait_video": 60, "timeout_ms": 20000}' \
  "{\"wait_file\": \"$W/end.cue\", \"timeout_ms\": 120000}" \
  '{"close": true}'
for n in W1 W2 W3; do
  watcher "$n" "$O_SID" "$W/w.script" --decode
  wait_for 10 ev "$n" 'any(.[]; .type == "VideoFrame" and .key)' || fail "watcher $n got no key frame: $(evs "$n")"
done
watcher W4 "$O_SID" "$W/w.script" --decode --transport webtransport
wait_for 10 ev W4 'any(.[]; .type == "VideoFrame" and .key)' || fail "watcher W4 (WebTransport) got no key frame: $(evs W4)"
wait_for 10 rung "$O_SID" watch '.wanted == true and .level == "full" and .slots == 4' ||
  fail "the watch rung with four watchers: $(jq -c .video.rungs "$W/rung.json" 2>/dev/null | head -c 600)"
rung "$O_SID" native '.wanted == true and .level == "full" and .slots == 1' ||
  fail "the native rung with four watchers: $(jq -c .video.rungs.native "$W/rung.json" | head -c 600)"
jq_at "$W/rung.json" '.video.encode.rungs.native.picture == [2560, 1440] and .video.encode.rungs.native.droppable == 0
    and .video.encode.rungs.watch.picture == [1280, 720] and .video.encode.rungs.watch.layers == 3' ||
  fail "salsa encode's rungs: $(jq -c .video.encode.rungs "$W/rung.json" | head -c 800)"
echo "ok: the opener on the native rung (2560x1440), four watchers on the watch rung (1280x720, three layers)"

# --- 2. Each watcher: a still first, then the watch rung's config and key frame ---------------------
for n in W1 W2 W3 W4; do
  wait_for 20 ev "$n" '[.[] | select(.type == "VideoFrame")] | length >= 60' || fail "watcher $n got under 60 frames: $(evs "$n")"
  ev "$n" '
    (map(.type) | index("Still")) as $s | (map(.type) | index("VideoConfig")) as $c
    | ([.[] | select(.type == "VideoFrame")][0].key == true)
    and $s != null and $c != null and $s < $c
    and ([.[] | select(.type == "Still")][0] | .reason == "join" and .jpeg == true and .width == 1280
      and .height == 720 and .surface == [2560, 1440])
    and ([.[] | select(.type == "VideoConfig")][0] | .width == 2560 and .height == 1440
      and .picture_width == 1280 and .picture_height == 720)' ||
    fail "watcher $n: a join Still (JPEG, 1280x720 of 2560x1440), then a 1280x720 VideoConfig and a key frame: $(evs "$n")"
  ev "$n" '[.[] | select(.type == "VideoFrame" and (.key | not))] as $f
    | ($f | length) > 0 and (([$f[] | select(.droppable)] | length) / ($f | length)) >= 0.4' ||
    fail "watcher $n: under 40% of its frames are droppable: $(frames_of "$n" | head -c 1000)"
done
echo "ok: each watcher gets a join still, then the watch rung's config and key frame; 40%+ droppable"

# --- 3. The opener: one key frame, and every watcher's stream decodes ---------------------------------
cue end
for n in W1 W2 W3 W4; do
  pw_done "$n" 30 || fail "watcher $n ended with $RC: $(tail -c 600 "$W/$n.err")"
  jq_at "$W/$n/video.json" '.decode_errors == 0 and .decoded == .frames and .frames >= 60 and .picture == [1280, 720]' ||
    fail "watcher $n's decode: $(cat "$W/$n/video.json" 2>/dev/null)"
done
echo "ok: every watcher decoded every frame it got"

# --- 4. The watch rung is held once no one watches, then stopped ---------------------------------------
wait_for 5 rung "$O_SID" watch '.wanted == false' || fail "the watch rung is still wanted: $(jq -c .video.rungs.watch "$W/rung.json")"
jq_at "$W/rung.json" '.video.encode.rungs.watch.held == true' ||
  fail "the unwanted watch rung isn't held: $(jq -c .video.encode.rungs.watch "$W/rung.json" | head -c 400)"
sleep 8
stopped() { dev_stats "$O_SID" "$W/stop.json" && jq_at "$W/stop.json" '.video.encode.rungs.watch == null'; }
wait_for 6 stopped || fail "the watch rung wasn't stopped about 10 s after its last watcher: $(jq -c .video.encode.rungs "$W/stop.json" | head -c 600)"
probe_done O 120 || fail "the opener didn't end"
jq_at "$W/O.json" '.error == null and .egress == "v" and .keyframes == 1 and .picture == [2560, 1440]
    and .watchers == [2, 3, 4, 5, 4, 3, 2, 1]' ||
  fail "the opener: one key frame for the whole session, and its Watchers counts: $(head -c 1000 "$W/O.json")"
echo "ok: the unwanted watch rung is held, then stopped; the opener had one key frame throughout"
