#!/usr/bin/env bash
# V's watch rung on per-frame QUIC streams, black-box, in --dev, on a 1024x768 vnc testenv playing
# ffplay's testsrc2 (every picture changes, and the watch rung's L1T2 makes every other access unit
# droppable). An opener over V; watchers A and S over WebTransport, S with a 64 KiB QUIC receive
# window that it stops reading for 4 s; watcher B over WSS. README §3a: a WebTransport watcher's
# droppable access units each ride a frame stream of their own, naming the frame they follow, which
# the edge resets when it falls behind.
# - A gets droppable access units on frame streams, each after the frame it names, and decodes
#   every frame it got; the dev stats count its frame streams.
# - S's stall: the edge resets frame streams that couldn't go (the dev stats count them), and S
#   goes on after it with every frame it got decoded, no video rule broken.
# - B, over WSS, gets droppable access units on its one stream, as before.
set -euo pipefail
source "$REPO_ROOT/checks/45-v-watch-rungs-watchers-stills/lib.sh"
trap cleanup45 EXIT

vnc_start D
v_env "$(video_toml dev-vnc "$D_PORT")"
video_on D
opener O dev-vnc 30000

steps "$W/ab.script" \
  '{"wait_key": 1, "timeout_ms": 10000}' \
  '{"wait_video": 120, "timeout_ms": 20000}' \
  "{\"wait_file\": \"$W/end.cue\", \"timeout_ms\": 30000}" \
  '{"close": true}'
steps "$W/s.script" \
  '{"wait_key": 1, "timeout_ms": 10000}' \
  '{"wait_video": 30, "timeout_ms": 10000}' \
  '{"stall_ms": 4000}' \
  '{"wait_video": 90, "timeout_ms": 20000}' \
  "{\"wait_file\": \"$W/end.cue\", \"timeout_ms\": 30000}" \
  '{"close": true}'
watcher A "$O_SID" "$W/ab.script" --decode --transport webtransport
watcher B "$O_SID" "$W/ab.script" --decode --transport wss
watcher S "$O_SID" "$W/s.script" --decode --transport webtransport --rcvbuf 65536
wait_for 30 ev A '[.[] | select(.type == "VideoFrame")] | length >= 120' || fail "A got too few frames: $(evs A)"
wait_for 30 ev B '[.[] | select(.type == "VideoFrame")] | length >= 120' || fail "B got too few frames: $(evs B)"
wait_for 40 ev S '[.[] | select(.type == "Step" and .step.wait_video == 90)] | length >= 1' ||
  fail "S didn't go on after its stall: $(evs S)"
number() { jq -rs 'map(select(.type == "Watchers")) | last | .you' "$W/$1/events.jsonl"; }
A_NUM=$(number A)
S_NUM=$(number S)
dev_stats "$O_SID" "$W/stats.json"
cue end
for n in A B S; do pw_done "$n" 30 || fail "watcher $n ended with $RC: $(tail -c 600 "$W/$n.err")"; done

# --- A: droppable access units on frame streams, each in its place ---------------------------------
frames_of A >"$W/a.frames"
jq -e '
  [.[] | select(.after != null)] as $f
  | ($f | length) >= 20
  and ([$f[] | select(.droppable and (.key | not))] | length) == ($f | length)
  and ([.[] | select(.after == null and .droppable)] | length) == 0' "$W/a.frames" >/dev/null ||
  fail "A's droppable frames, each on a frame stream: $(head -c 1500 "$W/a.frames")"
# Each came right after the frame it names: the client drops one that doesn't.
jq -e '[range(1; length) as $i | select(.[$i].after != null and .[$i].after != .[$i - 1].frame)]
  | length == 0' "$W/a.frames" >/dev/null || fail "A decoded a frame stream's frame out of its place"
jq -e --argjson n "$A_NUM" '.video.slots[] | select(.number == $n)
    | .rung == "watch" and .frame_streams.sent >= 20' "$W/stats.json" >/dev/null ||
  fail "A's slot in the dev stats: $(jq -c .video.slots "$W/stats.json" | head -c 800)"
echo "ok: A got $(jq '[.[] | select(.after != null)] | length' "$W/a.frames") droppable frames on frame streams"

# --- S: its stall resets frame streams --------------------------------------------------------------
jq -e --argjson n "$S_NUM" '.video.slots[] | select(.number == $n)
    | .rung == "watch" and .frame_streams.reset >= 1' "$W/stats.json" >/dev/null ||
  fail "S's stall reset no frame stream: $(jq -c .video.slots "$W/stats.json" | head -c 800)"
echo "ok: S's stall reset $(jq --argjson n "$S_NUM" '.video.slots[] | select(.number == $n) | .frame_streams.reset' "$W/stats.json") frame streams"

# --- B, over WSS: its droppable access units on its one stream ----------------------------------------
frames_of B >"$W/b.frames"
jq -e '([.[] | select(.after != null)] | length) == 0
  and ([.[] | select(.droppable)] | length) >= 20' "$W/b.frames" >/dev/null ||
  fail "B's frames over WSS: $(head -c 1500 "$W/b.frames")"
jq -e --argjson n "$(number B)" '.video.slots[] | select(.number == $n) | .frame_streams == null' \
  "$W/stats.json" >/dev/null || fail "B's slot in the dev stats: $(jq -c .video.slots "$W/stats.json" | head -c 800)"

# --- Every watcher decoded every frame it got -------------------------------------------------------
for n in A B S; do
  jq_at "$W/$n/video.json" '.decode_errors == 0 and .decoded == .frames' ||
    fail "watcher $n's decode: $(cat "$W/$n/video.json")"
done
probe_done O 90 || fail "the opener didn't end"
jq_at "$W/O.json" '.error == null' || fail "the opener: $(head -c 800 "$W/O.json")"
echo "ok: A, B and S decoded every frame they got"
