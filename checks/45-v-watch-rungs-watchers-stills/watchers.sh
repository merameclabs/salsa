#!/usr/bin/env bash
# Gate 45: the participant list, black-box, in --dev, on 1024x768 vnc testenvs.
# - A lone opener gets no Watchers. W1's join gives both a Watchers of count 2: numbers [1, 2],
#   roles controller and viewer, names dev, each `you` its own, after Joined and before any video.
# - W2's join makes the count 3, and W1's close 2; the opener saw 2, 3, 2, then 1 when the last
#   watcher left.
# - An agent's desktop with two watchers lists both as viewers; a take-over makes one controller
#   in a new Watchers, and the hand-back a viewer again.
set -euo pipefail
source "$REPO_ROOT/checks/45-v-watch-rungs-watchers-stills/lib.sh"
trap cleanup45 EXIT

vnc_start A
vnc_start B
v_env "$(
  video_toml dev-vnc "$A_PORT"
  video_toml dev-agent "$B_PORT"
)"
opener O dev-vnc 30000

# --- 1. A person's session ---------------------------------------------------------------------------
steps "$W/w1.script" '{"wait_watchers": 3, "timeout_ms": 15000}' "{\"wait_file\": \"$W/w1.cue\", \"timeout_ms\": 60000}" '{"close": true}'
steps "$W/w2.script" '{"wait_watchers": 3, "timeout_ms": 15000}' '{"wait_watchers": 2, "timeout_ms": 15000}' \
  "{\"wait_file\": \"$W/w2.cue\", \"timeout_ms\": 60000}" '{"close": true}'
sleep 1
watcher W1 "$O_SID" "$W/w1.script"
wait_for 10 ev W1 'any(.[]; .type == "Watchers")' || fail "W1 got no Watchers: $(evs W1)"
ev W1 '(map(.type) | index("Joined")) as $j | (map(.type) | index("Watchers")) as $w
  | ([.[] | select(.type | IN("VideoConfig", "VideoFrame", "Still", "CursorShape", "CursorPosition"))] | length) as $any
  | $j != null and $w != null and $j < $w
  and (if $any > 0 then ([to_entries[] | select(.value.type | IN("VideoConfig", "VideoFrame", "Still", "CursorShape", "CursorPosition")) | .key] | min) > $w else true end)
  and ([.[] | select(.type == "Watchers")][0] | .count == 2 and .numbers == [1, 2]
    and .roles == ["controller", "viewer"] and .names == ["dev", "dev"] and .you == 2)' ||
  fail "W1's first Watchers (after Joined, before any picture): $(evs W1)"
watcher W2 "$O_SID" "$W/w2.script"
wait_for 10 ev W2 'any(.[]; .type == "Watchers" and .count == 3)' || fail "W2's Watchers: $(evs W2)"
ev W2 '[.[] | select(.type == "Watchers")][0] | .numbers == [1, 2, 3] and .you == 3 and .roles == ["controller", "viewer", "viewer"]' ||
  fail "W2's first Watchers: $(evs W2)"
wait_for 10 ev W1 'any(.[]; .type == "Watchers" and .count == 3 and .you == 2)' || fail "W1 didn't hear of W2: $(evs W1)"
cue w1
pw_done W1 15 || fail "W1 ended with $RC: $(tail -c 600 "$W/W1.err")"
wait_for 10 ev W2 '[.[] | select(.type == "Watchers")] | last | .count == 2 and .numbers == [1, 3] and .you == 3' ||
  fail "W2 after W1's close: $(evs W2)"
cue w2
pw_done W2 15 || fail "W2 ended with $RC: $(tail -c 600 "$W/W2.err")"
probe_done O 60 || fail "the opener didn't end"
jq_at "$W/O.json" '.error == null and .watchers == [2, 3, 2, 1]' || fail "the opener's Watchers counts: $(head -c 800 "$W/O.json")"
echo "ok: a person's session lists its participants: none alone, then 2, 3, 2 and 1, with numbers, roles and names"

# --- 2. An agent's desktop: two watchers, a take-over and a hand-back ----------------------------------
call o1 session_open '{"target":"dev-agent","open_key":"watchers-1"}'
H=$(jq -er .sc.handle "$W/o1.json")
steps "$W/x.script" '{"wait_watchers": 2, "timeout_ms": 15000}' "{\"wait_file\": \"$W/x.cue\", \"timeout_ms\": 60000}" '{"close": true}'
watcher X1 "$H" "$W/x.script"
watcher X2 "$H" "$W/x.script"
X2_VIEWER=$(viewer_of X2)
wait_for 10 ev X1 'any(.[]; .type == "Watchers" and .count == 2 and .roles == ["viewer", "viewer"] and .you == 1)' ||
  fail "X1's Watchers on the agent's desktop: $(evs X1)"
lease t1 "$H" take_over "$X2_VIEWER"
[[ $HTTP_STATUS == 200 ]] || fail "take_over: HTTP $HTTP_STATUS: $(cat "$W/t1.json")"
wait_for 10 ev X1 '[.[] | select(.type == "Watchers")] | last | .roles == ["viewer", "controller"]' ||
  fail "X1 didn't see X2 take control: $(evs X1)"
lease h1 "$H" hand_back
[[ $HTTP_STATUS == 200 ]] || fail "hand_back: HTTP $HTTP_STATUS: $(cat "$W/h1.json")"
wait_for 10 ev X2 '[.[] | select(.type == "Watchers")] | last | .roles == ["viewer", "viewer"] and .you == 2' ||
  fail "X2 after the hand-back: $(evs X2)"
cue x
pw_done X1 15 || fail "X1 ended with $RC"
pw_done X2 15 || fail "X2 ended with $RC"
call c1 session_close "$(jq -nc --arg h "$H" '{handle: $h}')"
echo "ok: an agent's watchers are listed as viewers, and the lease holder as controller"
