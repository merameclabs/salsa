#!/usr/bin/env bash
# Gate 49: both rungs through the broker, with the software
# stand-in, in --dev, on a 2560x1440 vnc testenv playing ffplay's testsrc2, under `[budget]
# encode_units = 1`, which would hold any `salsa encode`'s watch rung at `off`.
# - The opener over V: the native rung from the broker, 2560x1440, one layer.
# - Two watchers (salsa-dev probe watch --decode): each a join Still, then the watch rung's
#   VideoConfig (1280x720, color bt601-limited) and a key frame; they decode every frame they get,
#   and at least 40% of their delta frames are droppable (two layers).
# - The dev stats: the watch rung from the broker at two layers with droppable access units.
# - GET /api/dev/budget: the session's rungs say encoder broker, units 0, the watch rung at full;
#   encode_units.used is 0.
set -euo pipefail
source "$REPO_ROOT/checks/49-gpu-encode-broker/lib.sh"
trap cleanup49 EXIT

vnc_start A --size 2560x1440
v_env "$(printf '%s\n' "$SOFT"; budget_toml 4 1; video_toml dev-vnc "$A_PORT")"
B=$(broker_pid)
video_on A
opener O dev-vnc 90000
wait_for 10 rung "$O_SID" native '.wanted == true and .level == "full"' ||
  fail "the opener's native rung: $(jq -c .video.rungs "$W/rung.json" 2>/dev/null | head -c 600)"
composed() { dev_stats "$O_SID" "$W/f.json" && jq_at "$W/f.json" '.video.frame_done != null'; }
wait_for 15 composed || fail "salsa frame composed nothing of the session: $(jq -c .video "$W/f.json" | head -c 600)"

steps "$W/w.script" \
  '{"wait_key": 1, "timeout_ms": 10000}' \
  '{"wait_video": 60, "timeout_ms": 20000}' \
  "{\"wait_file\": \"$W/end.cue\", \"timeout_ms\": 120000}" \
  '{"close": true}'
for n in W1 W2; do
  watcher "$n" "$O_SID" "$W/w.script" --decode
  wait_for 10 ev "$n" 'any(.[]; .type == "VideoFrame" and .key)' || fail "watcher $n got no key frame: $(evs "$n")"
done
for n in W1 W2; do
  wait_for 20 ev "$n" '[.[] | select(.type == "VideoFrame")] | length >= 60' || fail "watcher $n got under 60 frames: $(evs "$n")"
  ev "$n" '
    (map(.type) | index("Still")) as $s | (map(.type) | index("VideoConfig")) as $c
    | $s != null and $c != null and $s < $c
    and ([.[] | select(.type == "VideoFrame")][0].key == true)
    and ([.[] | select(.type == "VideoConfig")][0] | .picture_width == 1280 and .picture_height == 720
      and .color == "bt601-limited")' ||
    fail "watcher $n: a join Still, then a 1280x720 bt601-limited VideoConfig and a key frame: $(evs "$n")"
  ev "$n" '[.[] | select(.type == "VideoFrame" and (.key | not))] as $f
    | ($f | length) > 0 and (([$f[] | select(.droppable)] | length) / ($f | length)) >= 0.4' ||
    fail "watcher $n: under 40% of its delta frames are droppable: $(frames_of "$n" | head -c 1000)"
done
stats_at r "$O_SID"
enc r ".encoder.kind == \"broker\" and .pid == $B
    and .rungs.native.picture == [2560, 1440] and .rungs.native.layers == 1 and .rungs.native.droppable == 0
    and .rungs.watch.picture == [1280, 720] and .rungs.watch.layers == 2 and .rungs.watch.droppable > 0" ||
  fail "the broker's rungs: $(jq -c .video.encode.rungs "$W/r.json" | head -c 800)"
echo "ok: both rungs from the broker; watchers join at a key frame, with two layers"

budget_at bud
jq -e --arg s "$O_SID" '
    [.rungs[] | select(.session == $s)] as $r
    | ($r | length) == 2 and all($r[]; .encoder == "broker" and .units == 0)
    and ([$r[] | select(.rung == "watch")][0].level == "full")
    and .encode_units.used == 0 and .encode_units.max == 1' "$W/bud.json" >/dev/null ||
  fail "the budget's view of a broker session: $(head -c 800 "$W/bud.json")"
echo "ok: a broker session's rungs count no encode units"

cue end
for n in W1 W2; do
  pw_done "$n" 30 || fail "watcher $n ended with $RC: $(tail -c 600 "$W/$n.err")"
  jq_at "$W/$n/video.json" '.decode_errors == 0 and .decoded == .frames and .frames >= 60 and .picture == [1280, 720]' ||
    fail "watcher $n's decode: $(cat "$W/$n/video.json" 2>/dev/null)"
done
echo ok
