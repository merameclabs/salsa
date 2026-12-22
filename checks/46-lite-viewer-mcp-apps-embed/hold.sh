#!/usr/bin/env bash
# Gate 46: an agent's live views are held while a person holds the lease, black-box, in --dev, on
# a 1024x768 vnc testenv playing a video.
# - Live views L (V) and L2 (stills), the person's watcher P, who takes over, moves the pointer and
#   hands back, and the person's watcher Q, who only watches. Between L's Lease `person` and its
#   Lease `agent`, L gets no VideoConfig, VideoFrame, Still, CursorShape or CursorPosition, and L2
#   no Still; meanwhile Q gets video and the pointer's positions.
# - After the hand-back: within 3 s, L gets a Still (join), then a VideoConfig and a key frame; L2
#   gets stills again.
# - With live view L3 the watch rung's only slot (the person's P3 on stills), the session's dev
#   stats show the rung not wanted while P3 holds the lease, and wanted again after the hand-back.
# - P3's stills go on while it holds the lease, so the hub keeps one made during the take-over.
#   None of them reaches L3 at the hand-back: every still L3 gets from its Lease
#   `agent` on is of a frame no older than the newest there was at the hand-back, which the dev
#   stats give (`video.stills.live_floor.still`). (That a still of that very frame, kept from
#   the take-over, isn't served either is the hub test
#   `a_returning_live_view_gets_no_picture_from_the_take_over`'s: sources can't show it.)
# - With the video stopped, so the screen no longer changes: live view L5 returns from a take-over
#   with a still made for it, of the frame the kept one showed. A stills watcher P5 that joins
#   after that gets its picture at once, the same frame, not only when the screen next changes.
set -euo pipefail
source "$REPO_ROOT/checks/46-lite-viewer-mcp-apps-embed/lib.sh"
trap cleanup45 EXIT

vnc_start A
v_env "$(video_toml dev-agent "$A_PORT")"
video_on A
call o1 session_open '{"target":"dev-agent","open_key":"hold-1"}'
H=$(jq -er .sc.handle "$W/o1.json")
SID=$(sid_of "$H")

# --- 1 and 2. A take-over and a hand-back ------------------------------------------------------
# L listens 3.5 s after its Lease agent: a wait_key step counts key frames since Join, and Q's and
# P's joins make the shared watch rung send L key frames before the take-over, so one would end at
# once.
steps "$W/l.script" '{"wait_key": 1, "timeout_ms": 15000}' \
  '{"wait_lease": {"state": "person", "role": "viewer"}, "timeout_ms": 40000}' \
  '{"wait_lease": {"state": "agent", "role": "viewer"}, "timeout_ms": 40000}' \
  '{"sleep_ms": 3500}' '{"close": true}'
steps "$W/l2.script" '{"wait_still": 1, "timeout_ms": 15000}' \
  '{"wait_lease": {"state": "person", "role": "viewer"}, "timeout_ms": 40000}' \
  '{"wait_lease": {"state": "agent", "role": "viewer"}, "timeout_ms": 40000}' '{"sleep_ms": 3000}' '{"close": true}'
steps "$W/p.script" '{"wait_key": 1, "timeout_ms": 15000}' "{\"wait_file\": \"$W/p.cue\", \"timeout_ms\": 60000}" \
  '{"lease": "take_over"}' '{"sleep_ms": 500}' '{"pointer": {"x": 100, "y": 100, "buttons": 0}}' '{"sleep_ms": 300}' \
  '{"pointer": {"x": 300, "y": 200, "buttons": 0}}' '{"sleep_ms": 300}' '{"pointer": {"x": 500, "y": 300, "buttons": 0}}' \
  '{"sleep_ms": 2000}' '{"lease": "hand_back"}' '{"sleep_ms": 4000}' '{"close": true}'
steps "$W/q.script" '{"wait_key": 1, "timeout_ms": 15000}' "{\"wait_file\": \"$W/q.cue\", \"timeout_ms\": 90000}" '{"close": true}'
live_bg L "$H" "$W/l.script"
live_bg L2 "$H" "$W/l2.script" --egress stills
pw_bg Q "$H" "$W/q.script"
pw_bg P "$H" "$W/p.script"
for n in L Q P; do
  wait_for 15 ev "$n" 'any(.[]; .type == "VideoFrame" and .key)' || fail "$n saw no key frame: $(reason_of "$n")"
done
wait_for 15 ev L2 'any(.[]; .type == "Still")' || fail "L2 saw no still: $(reason_of L2)"
cue p
pw_done P 40 || fail "the person's watcher ended with $RC: $(reason_of P)"
pw_done L 30 || fail "live view L ended with $RC: $(reason_of L)"
pw_done L2 30 || fail "live view L2 ended with $RC: $(reason_of L2)"
cue q
pw_done Q 15 || fail "watcher Q ended with $RC: $(reason_of Q)"

T1=$(at_ms L Lease '.state == "person"')
[[ -n $T1 ]] || fail "L got no Lease person: $(evs L)"
T2=$(at_ms L Lease ".state == \"agent\" and .at_ms > $T1")
[[ -n $T2 ]] || fail "L got no Lease agent after its Lease person: $(evs L)"
n=$(pictures_between L "$T1" "$T2")
[[ $n == 0 ]] || fail "L got $n picture messages while the person held the lease: $(evs L)"
q_frames=$(jq -s --argjson a "$T1" --argjson b "$T2" '[.[] | select(.type == "VideoFrame" and .at_ms > $a and .at_ms < $b)] | length' "$W/Q/events.jsonl")
q_cursor=$(jq -s --argjson a "$T1" --argjson b "$T2" '[.[] | select(.type == "CursorPosition" and .at_ms > $a and .at_ms < $b)] | length' "$W/Q/events.jsonl")
((q_frames > 10 && q_cursor > 0)) || fail "watcher Q got $q_frames frames and $q_cursor positions meanwhile: the take-over didn't happen as planned"
S=$(at_ms L Still ".at_ms >= $T2 and .reason == \"join\"")
[[ -n $S ]] || fail "L got no Still (join) after the hand-back: $(evs L)"
# The order is the stream's: the hub sends the cached VideoConfig and the key frame in one batch,
# so they often share a millisecond.
ev L --argjson t "$T2" '[.[] | select(.at_ms >= $t and (.type | IN("Still", "VideoConfig", "VideoFrame")))]
    | (map(.type == "Still" and .reason == "join") | index(true)) as $s
    | (map(.type == "VideoConfig") | index(true)) as $c
    | (map(.type == "VideoFrame" and .key) | index(true)) as $k
    | $s != null and $c != null and $k != null and $s < $c and $c < $k' ||
  fail "L got no VideoConfig and key frame after its still: $(evs L)"
K=$(at_ms L VideoFrame ".at_ms >= $S and .key")
((K - T2 <= 3000)) || fail "L's key frame came $((K - T2)) ms after the hand-back; want at most 3,000"
U1=$(at_ms L2 Lease '.state == "person"')
U2=$(at_ms L2 Lease ".state == \"agent\" and .at_ms > ${U1:-0}")
[[ -n $U1 && -n $U2 ]] || fail "L2's Leases: $(evs L2)"
n=$(pictures_between L2 "$U1" "$U2")
[[ $n == 0 ]] || fail "L2 got $n picture messages while the person held the lease: $(evs L2)"
[[ -n $(at_ms L2 Still ".at_ms > $U2") ]] || fail "L2 got no still after the hand-back: $(evs L2)"
echo "ok: live views get no picture or cursor while a person holds the lease ($((T2 - T1)) ms), and come back with a still and a key frame $((K - T2)) ms after"

# --- 3. A held live view keeps no rung busy ------------------------------------------------------
# L3 stays 3 s after its key frame, so that the dev stats can see the rung wanted again while it
# is attached.
steps "$W/l3.script" '{"wait_key": 1, "timeout_ms": 15000}' \
  '{"wait_lease": {"state": "person", "role": "viewer"}, "timeout_ms": 40000}' \
  '{"wait_lease": {"state": "agent", "role": "viewer"}, "timeout_ms": 40000}' \
  '{"wait_key": 2, "timeout_ms": 15000}' '{"sleep_ms": 3000}' '{"close": true}'
steps "$W/p3.script" '{"wait_still": 1, "timeout_ms": 15000}' "{\"wait_file\": \"$W/p3a.cue\", \"timeout_ms\": 60000}" \
  '{"lease": "take_over"}' "{\"wait_file\": \"$W/p3b.cue\", \"timeout_ms\": 60000}" '{"lease": "hand_back"}' \
  '{"sleep_ms": 3000}' '{"close": true}'
live_bg L3 "$H" "$W/l3.script"
pw_bg P3 "$H" "$W/p3.script" --egress stills
wait_for 15 ev L3 'any(.[]; .type == "VideoFrame" and .key)' || fail "L3 saw no key frame: $(reason_of L3)"
viewer_of P3 >/dev/null
wait_for 10 rung "$SID" watch '.wanted == true' || fail "the watch rung isn't wanted with L3 on it: $(jq -c .video.rungs "$W/rung.json")"
cue p3a
wait_for 10 rung "$SID" watch '.wanted == false' ||
  fail "the watch rung is still wanted while its only slot, a live view, is held: $(jq -c .video.rungs "$W/rung.json")"
# The person's page is on stills: two more reach it during the take-over, so the hub's kept still
# is one made while the person held the session.
# shellcheck disable=SC2016  # jq's variables
wait_for 15 ev P3 '(map(.type == "Lease" and .state == "person") | index(true)) as $p
    | $p != null and ([.[$p:][] | select(.type == "Still")] | length >= 2)' ||
  fail "P3 got no two stills while it held the lease: $(evs P3)"
cue p3b
wait_for 10 rung "$SID" watch '.wanted == true' || fail "the watch rung isn't wanted again after the hand-back: $(jq -c .video.rungs "$W/rung.json")"
FLOOR=$(jq -r '.video.stills.live_floor.still // empty' "$W/rung.json")
[[ $FLOOR =~ ^[0-9]+$ ]] && ((FLOOR > 0)) || fail "the dev stats have no live_floor after the hand-back: $(jq -c .video.stills "$W/rung.json")"
pw_done L3 30 || fail "live view L3 ended with $RC: $(reason_of L3)"
pw_done P3 15 || fail "P3 ended with $RC: $(reason_of P3)"
echo "ok: a held live view counts as away: the rung it alone wanted isn't wanted while the person holds the lease"

# --- 4. Nothing made during the take-over reaches the live view at the hand-back ----------------
# shellcheck disable=SC2016  # jq's variables
ev L3 --argjson f "$FLOOR" '(map(.type == "Lease" and .state == "person") | index(true)) as $p
    | .[$p:] | (map(.type == "Lease" and .state == "agent") | index(true)) as $a
    | [.[$a:][] | select(.type == "Still")] | length > 0 and all(.[]; .source >= $f)' ||
  fail "L3 got a still older than frame $FLOOR, the newest at the hand-back, or none: $(evs L3)"
held=$(jq -s '(map(.type == "Lease" and .state == "person") | index(true)) as $p | .[$p:]
    | (map(.type == "Lease" and .state == "agent") | index(true)) as $a | [.[:$a][] | select(.type == "Still") | .source] | max' "$W/P3/events.jsonl")
back=$(jq -s '(map(.type == "Lease" and .state == "person") | index(true)) as $p | .[$p:]
    | (map(.type == "Lease" and .state == "agent") | index(true)) as $a | [.[$a:][] | select(.type == "Still")][0].source' "$W/L3/events.jsonl")
echo "ok: L3's first still after the hand-back is of frame $back, no older than $FLOOR, the newest at the hand-back (the person's page got stills up to frame $held while it held the lease)"

# --- 5. A stills watcher that joins after a live view's return to an unchanged screen ------------
video_off
# The screen must have stopped changing before the take-over, or the still made for L5's return
# shows a newer frame than the kept one and isn't the case this step checks. A stills watcher gets
# a still at each change, so one that gets only its first in 2 s shows a still screen.
steps "$W/quiet.script" '{"wait_still": 1, "timeout_ms": 15000}' '{"sleep_ms": 2000}' '{"close": true}'
quiet() {
  pw S5 "$H" "$W/quiet.script" --egress stills
  [[ $RC == 0 ]] || fail "the stills watcher that waits for a still screen ended with $RC: $(reason_of S5)"
  ev S5 '[.[] | select(.type == "Still")] | length == 1'
}
wait_for 30 quiet || fail "the screen didn't stop changing within 30 s of the video's end: $(evs S5)"
steps "$W/l5.script" '{"wait_still": 1, "timeout_ms": 15000}' \
  '{"wait_lease": {"state": "person", "role": "viewer"}, "timeout_ms": 40000}' \
  '{"wait_lease": {"state": "agent", "role": "viewer"}, "timeout_ms": 40000}' \
  '{"wait_still": 2, "timeout_ms": 15000}' "{\"wait_file\": \"$W/l5.cue\", \"timeout_ms\": 60000}" '{"close": true}'
steps "$W/p4.script" '{"wait_still": 1, "timeout_ms": 15000}' "{\"wait_file\": \"$W/p4.cue\", \"timeout_ms\": 60000}" \
  '{"lease": "take_over"}' '{"sleep_ms": 1500}' '{"lease": "hand_back"}' '{"sleep_ms": 500}' '{"close": true}'
steps "$W/p5.script" '{"wait_still": 1, "timeout_ms": 5000}' '{"close": true}'
live_bg L5 "$H" "$W/l5.script"
pw_bg P4 "$H" "$W/p4.script"
wait_for 15 ev L5 'any(.[]; .type == "Still")' || fail "L5 saw no still: $(reason_of L5)"
wait_for 15 ev P4 'any(.[]; .type == "Still")' || fail "P4 saw no still: $(reason_of P4)"
cue p4
pw_done P4 30 || fail "P4 ended with $RC: $(reason_of P4)"
# shellcheck disable=SC2016  # jq's variables
BACK='(map(.type == "Lease" and .state == "person") | index(true)) as $p | .[($p // length):]
    | (map(.type == "Lease" and .state == "agent") | index(true)) as $a | [.[($a // length):][] | select(.type == "Still")][0].source'
wait_for 15 ev L5 "$BACK != null" || fail "L5 got no still after the hand-back: $(reason_of L5)"
RETURNED=$(jq -s "$BACK" "$W/L5/events.jsonl")
# The same frame as its first still, the kept one before the take-over: nothing changed meanwhile.
BEFORE=$(jq -s '[.[] | select(.type == "Still")][0].source' "$W/L5/events.jsonl")
[[ $BEFORE == "$RETURNED" ]] ||
  fail "the screen changed during the take-over (frame $BEFORE before it, $RETURNED at L5's return): the still screen this part needs didn't hold"
# L5's still was made for its return. P5 joins now, on stills, and is owed the kept one at once.
pw P5 "$H" "$W/p5.script" --egress stills
[[ $RC == 0 ]] || fail "a stills watcher that joined after the live view's return got no still within 5 s: $(reason_of P5)"
cue l5
pw_done L5 15 || fail "live view L5 ended with $RC: $(reason_of L5)"
FIRST=$(jq -s '[.[] | select(.type == "Still")][0].source' "$W/P5/events.jsonl")
# The same frame again: the screen didn't change in between either, so this was the path this
# step checks (a changed screen brings a still by itself).
[[ $FIRST == "$RETURNED" ]] ||
  fail "the screen changed between L5's return (frame $RETURNED) and P5's first still (frame $FIRST): the still screen this part needs didn't hold"
P5_MS=$(($(at_ms P5 Still) - $(at_ms P5 Joined)))
echo "ok: a stills watcher that joins after a live view's return to an unchanged screen gets its picture $P5_MS ms after its Joined (frame $FIRST, the one made for the return)"

call c1 session_close "$(jq -nc --arg h "$H" '{handle: $h}')"
