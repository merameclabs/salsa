#!/usr/bin/env bash
# Gate 45: delivery on the watch rung, black-box, in --dev, on a 1920x1080 vnc testenv playing
# ffplay's testsrc2. An opener over V; watchers A and B read every message; watcher S has a 64 KiB
# receive buffer and stops reading for 6 s.
# - While S is congested it misses droppable frames first. On L1T3's watch rung it may then miss
#   middle-layer frames, after each of which it gets only base-layer frames until the base layer's
#   next; once it misses a base-layer frame it gets nothing until a key frame. The layers are told
#   apart by each temporal unit's layer (AV1's temporal id, which probe watch logs as `layer`: 0
#   for the base layer, 1 for the middle, 2 for the top), as checks/desktop/watch-layers.sh does.
# - After the stall: a Still (behind), then a VideoConfig and a key frame; S decodes every frame it
#   got. The dev stats count S's drops and show it live again.
# - A and B get the same frames, gap for gap, over the whole time; the opener gets no key frame
#   beyond its first.
# - Two joins right after a watch key frame share one request, answered no sooner than 2 s after
#   that key frame.
set -euo pipefail
source "$REPO_ROOT/checks/45-v-watch-rungs-watchers-stills/lib.sh"
trap cleanup45 EXIT

vnc_start D --size 1920x1080
v_env "$(video_toml dev-vnc "$D_PORT")"
video_on D
opener O dev-vnc 120000

steps "$W/ab.script" \
  '{"wait_key": 1, "timeout_ms": 10000}' \
  "{\"wait_file\": \"$W/end.cue\", \"timeout_ms\": 120000}" \
  '{"close": true}'
steps "$W/s.script" \
  '{"wait_key": 1, "timeout_ms": 10000}' \
  '{"wait_video": 30, "timeout_ms": 10000}' \
  '{"stall_ms": 6000}' \
  '{"wait_key": 2, "timeout_ms": 10000}' \
  '{"wait_video": 90, "timeout_ms": 15000}' \
  "{\"wait_file\": \"$W/end.cue\", \"timeout_ms\": 120000}" \
  '{"close": true}'
watcher A "$O_SID" "$W/ab.script" --decode
watcher B "$O_SID" "$W/ab.script" --decode
watcher S "$O_SID" "$W/s.script" --decode --rcvbuf 65536
wait_for 40 ev S '[.[] | select(.type == "VideoFrame" and .key)] | length >= 2' ||
  fail "S got no second key frame after its stall: $(evs S)"
wait_for 10 ev S '[.[] | select(.type == "VideoFrame")] | length >= 90' || fail "S didn't go on after its rejoin: $(evs S)"
S_NUM=$(jq -rs 'map(select(.type == "Watchers")) | last | .you' "$W/S/events.jsonl")
[[ $S_NUM =~ ^[0-9]+$ ]] || fail "S got no Watchers naming it: $(evs S)"
dev_stats "$O_SID" "$W/after.json"
jq -e --argjson n "$S_NUM" '.video.slots[] | select(.number == $n)
    | .rung == "watch" and .state == "live" and .dropped >= 1' "$W/after.json" >/dev/null ||
  fail "S's slot in the dev stats: $(jq -c .video.slots "$W/after.json" | head -c 800)"
echo "ok: S stalled, fell behind, and came back live; the dev stats count its drops"

# --- What S missed, against A's frames ----------------------------------------------------------------
frames_of A >"$W/a.frames"
frames_of B >"$W/b.frames"
frames_of S >"$W/s.frames"
jq -s -e '
  (.[0] | map({key: (.frame | tostring), value: .}) | from_entries) as $a
  | .[1] as $s
  | ([.[1][] | select(.key)] | .[1].frame) as $rejoin
  | ($s | map(.frame) | map(select(. < $rejoin))) as $got
  | ($a | to_entries | map(.value) | map(select(.frame >= $s[0].frame and .frame < $rejoin)) | map(.frame)) as $sent
  | ($sent - $got) as $missed
  | def base: $a[tostring] | .key or .layer == 0;
  # every frame S got before its rejoin is one A got
  ($got - ($a | keys | map(tonumber))) == []
  # it missed some while congested, and the first ones it missed were droppable
  and ($missed | length) >= 1
  and ([$missed[] | select($a[tostring].droppable)] | length) >= 1
  # after a middle-layer frame it missed, it got only base-layer frames until the next base-layer one
  and ([$missed[] | select((base | not) and ($a[tostring].droppable | not))] | all(. as $m
       | ([$sent[] | select(. > $m and base)] | min) as $next
       | [$got[] | select(. > $m and ($next == null or . < $next) and (base | not))] == []))
  # once it missed a base-layer frame, it got nothing more until its rejoin key frame
  and (([$missed[] | select(base)] | min) as $ref
       | $ref == null or ([$got[] | select(. > $ref)] | length) == 0)' \
  "$W/a.frames" "$W/s.frames" >/dev/null ||
  fail "S's frames against A's: droppable ones missed first, only base-layer ones after a missed middle-layer one, and nothing after a missed base-layer one: S $(head -c 1500 "$W/s.frames")"
ev S '
  ([.[] | select(.type == "VideoFrame" and .key)][1]) as $k
  | ([.[] | select(.type == "Still" and .reason == "behind")][0]) as $st
  | ([.[] | select(.type == "VideoConfig")][1]) as $c
  | $st != null and $c != null and $k != null and $st.t_ms <= $c.t_ms and $c.t_ms <= $k.t_ms' ||
  fail "S after its stall: a Still (behind), then a VideoConfig, then a key frame: $(evs S)"
echo "ok: S missed droppable frames first, then by layer, top first, then everything until a behind still and a key frame"

# --- Two joins right after a watch key frame -------------------------------------------------------
# S's rejoin asked for a key frame under the 2 s rule: let it come. Then J0 joins, which makes a
# watch key frame (A sees it too), and J1 and J2 join at once after it: theirs comes 2 s later.
sleep 3
steps "$W/j.script" '{"wait_key": 1, "timeout_ms": 10000}' '{"close": true}'
a_keys() { jq -s '[.[] | select(.type == "VideoFrame" and .key)] | length' "$W/A/events.jsonl"; }
KEYS0=$(a_keys)
pw_bg J0 "$O_SID" "$W/j.script"
more_keys() { (($(a_keys) > KEYS0)); }
wait_for 10 more_keys || fail "J0's join made no watch key frame that A saw: $(evs J0)"
LAST_KEY_AT=$(jq -s '[.[] | select(.type == "VideoFrame" and .key)] | last | .at_ms' "$W/A/events.jsonl")
dev_stats "$O_SID" "$W/before-joins.json"
REQ0=$(jq -r '.video.rungs.watch.join_requests' "$W/before-joins.json")
pw_bg J1 "$O_SID" "$W/j.script"
pw_bg J2 "$O_SID" "$W/j.script"
pw_done J0 15 || fail "J0 ended with $RC: $(tail -c 600 "$W/J0.err")"
pw_done J1 15 || fail "J1 ended with $RC: $(tail -c 600 "$W/J1.err")"
pw_done J2 15 || fail "J2 ended with $RC: $(tail -c 600 "$W/J2.err")"
K1=$(jq -s '[.[] | select(.type == "VideoFrame" and .key)][0]' "$W/J1/events.jsonl")
K2=$(jq -s '[.[] | select(.type == "VideoFrame" and .key)][0]' "$W/J2/events.jsonl")
[[ $(jq -r .frame <<<"$K1") == $(jq -r .frame <<<"$K2") ]] || fail "J1 and J2 got different key frames: $K1 / $K2"
GAP=$(($(jq -r .at_ms <<<"$K1") - LAST_KEY_AT))
((GAP >= 1700 && GAP <= 2600)) || fail "the joins' key frame came ${GAP} ms after the rung's last one (the 2 s rule: 1700-2600)"
dev_stats "$O_SID" "$W/after-joins.json"
REQ1=$(jq -r '.video.rungs.watch.join_requests' "$W/after-joins.json")
((REQ1 == REQ0 + 1)) || fail "two joins made $((REQ1 - REQ0)) key-frame requests, not 1"
echo "ok: two joins share one key-frame request, ${GAP} ms after the rung's last key frame (KEYS0=$KEYS0)"

# --- A and B, and the opener ---------------------------------------------------------------------------
cue end
for n in A B S; do pw_done "$n" 30 || fail "watcher $n ended with $RC: $(tail -c 600 "$W/$n.err")"; done
for n in A B S; do
  jq_at "$W/$n/video.json" '.decode_errors == 0 and .decoded == .frames' || fail "watcher $n's decode: $(cat "$W/$n/video.json")"
done
jq -s -e '
  (.[0] | map(.frame)) as $a | (.[1] | map(.frame)) as $b
  | ([$a[0], $b[0]] | max) as $lo | ([$a[-1], $b[-1]] | min) as $hi
  | ($a | map(select(. >= $lo and . <= $hi))) == ($b | map(select(. >= $lo and . <= $hi)))' \
  "$W/a.frames" "$W/b.frames" >/dev/null ||
  fail "A's and B's frames differ while S stalled: A $(head -c 600 "$W/a.frames") B $(head -c 600 "$W/b.frames")"
probe_done O 120 || fail "the opener didn't end"
jq_at "$W/O.json" '.error == null and .keyframes == 1' || fail "the opener got key frames beyond its first: $(head -c 800 "$W/O.json")"
echo "ok: A and B got the same frames throughout; the opener had one key frame"
