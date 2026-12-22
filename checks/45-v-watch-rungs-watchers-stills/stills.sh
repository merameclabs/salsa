#!/usr/bin/env bash
# Gate 45: the stills egress, black-box, in --dev, on 1024x768 vnc testenvs.
# - A stills watcher of a session playing a video gets Stills alone (reason stills, JPEGs of
#   960x720, the picture fitted into 1280x720), at most two a second and at least 6 in 5 s; once
#   the video stops and the screen stills, at most one more in the next 3 s.
# - It isn't a V viewer, makes no rung wanted, and shows in the dev stats' slots as stills.
# - An Open that asks for stills is refused (egress_unsupported) and starts nothing.
# - An agent's desktop takes a stills watcher.
set -euo pipefail
source "$REPO_ROOT/checks/45-v-watch-rungs-watchers-stills/lib.sh"
trap cleanup45 EXIT

vnc_start A
vnc_start B
v_env "$(
  video_toml dev-vnc "$A_PORT"
  video_toml dev-agent "$B_PORT"
)"
video_on A
opener O dev-vnc 60000

# --- 1. Stills alone, at most two a second --------------------------------------------------------
steps "$W/t.script" \
  '{"wait_still": 1, "timeout_ms": 5000}' \
  '{"sleep_ms": 5000}' \
  "{\"wait_file\": \"$W/still.cue\", \"timeout_ms\": 60000}" \
  '{"sleep_ms": 4000}' \
  '{"close": true}'
watcher T "$O_SID" "$W/t.script" --egress stills
wait_for 10 ev T '[.[] | select(.type == "Still")] | length >= 2' || fail "the stills watcher got under 2 stills: $(evs T)"
dev_stats "$O_SID" "$W/s1.json"
jq_at "$W/s1.json" '.video.viewers == {"v": 1, "rects": 0, "passthrough": 0}
    and .video.rungs.watch.wanted == false and .video.encode.rungs.watch == null
    and ([.video.slots[] | select(.egress == "stills")] | length) == 1
    and ([.video.slots[] | select(.egress == "stills")][0] | .rung == null and .state == null)' ||
  fail "the dev stats with a stills watcher: $(jq -c '{viewers: .video.viewers, rungs: .video.rungs, slots: .video.slots}' "$W/s1.json" | head -c 1000)"
sleep 6
ev T '[.[] | select(.type == "VideoConfig" or .type == "VideoFrame")] | length == 0' ||
  fail "the stills watcher got video: $(evs T)"
ev T '[.[] | select(.type == "Still")] as $s
  | all($s[]; .reason == "stills" and .jpeg == true and .width == 960 and .height == 720 and .surface == [1024, 768])
  and (([$s[] | select(.t_ms >= $s[0].t_ms and .t_ms < $s[0].t_ms + 5000)] | length) as $n
    | $n >= 6 and $n <= 11)
  and ([range(1; $s | length) as $i | $s[$i].t_ms - $s[$i - 1].t_ms] | all(. >= 400))' ||
  fail "the stills: reason stills, 960x720 JPEGs, 6-11 in 5 s, no two within 400 ms: $(jq -c 'select(.type == "Still") | [.t_ms, .reason, .width, .height, .bytes]' "$W/T/events.jsonl" | head -c 1500)"
echo "ok: a stills watcher gets 960x720 JPEG stills alone, at most two a second; it isn't a V viewer"

# --- 2. A still screen: at most one more ------------------------------------------------------------
video_off
sleep 1
OFF_AT=$(($(date +%s%N) / 1000000)) # wall clock: held against the stills' at_ms, which are on it
cue still
pw_done T 20 || fail "the stills watcher ended with $RC: $(tail -c 600 "$W/T.err")"
jq -se --argjson t "$OFF_AT" '[.[] | select(.type == "Still" and .at_ms >= $t)] | length <= 1' "$W/T/events.jsonl" >/dev/null ||
  fail "stills kept coming from a still screen: $(jq -c 'select(.type == "Still") | [.at_ms, .bytes]' "$W/T/events.jsonl" | tail -n 8)"
echo "ok: a still screen gives no more stills"

# --- 3. An Open can't ask for stills ---------------------------------------------------------------
before=$(adapters)
desktop X dev-agent --egress stills --expect-error egress_unsupported
[[ $RC == 0 ]] || fail "an Open asking for stills: $(cat "$W/X.json" "$W/X.err" | head -c 600)"
sleep 0.5
[[ $(adapters) == "$before" ]] || fail "an Open refused for stills started an adapter"
echo "ok: an Open asking for stills is refused with egress_unsupported, and starts nothing"

# --- 4. An agent's desktop takes a stills watcher ---------------------------------------------------
call o1 session_open '{"target":"dev-agent","open_key":"stills-1"}'
H=$(jq -er .sc.handle "$W/o1.json")
steps "$W/g.script" '{"wait_still": 1, "timeout_ms": 10000}' '{"close": true}'
pw G "$H" "$W/g.script" --egress stills
[[ $RC == 0 ]] || fail "a stills watcher of an agent's desktop: $(tail -c 600 "$W/G.err")"
ev G '[.[] | select(.type == "Still")][0] | .reason == "stills" and .jpeg == true' || fail "the agent desktop's still: $(evs G)"
call c1 session_close "$(jq -nc --arg h "$H" '{handle: $h}')"
echo "ok: an agent's desktop takes a stills watcher"
