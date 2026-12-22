#!/usr/bin/env bash
# Gate 31: watching an agent's desktop, black-box, in --dev, with `salsa-dev probe watch` as the
# watcher, on the fake desktop (1920 x 1080, which logs every input event) and FreeRDP's shadow
# server.
# - A V watcher joins by the agent session's handle: Joined (channel 16, viewer), then Lease
#   before any picture or cursor message, then a key frame; the encoder's hold lifts while it
#   watches and comes back after.
# - CursorPosition: the agent's drag reaches the watcher at most one per 33 ms, ending at the
#   drag's last point; a watcher that joins later gets that position at once.
# - Input: the watcher's pointer is dropped (not_controller) until it holds the lease; then its
#   click and key reach the fake desktop; at the hand-back its held key is released; after it,
#   its input is dropped again. wait_event counts what it did.
# - The holder's Close leaves the lease paused (released).
# - A rects watcher gets the display stream; the agent's session_close ends a watcher with
#   Closed{client_closed}; an unknown handle and an ssh session's handle are unknown_session.
# - An rdp agent session is watched over V, and refused over rects (egress_unsupported).
set -euo pipefail
source "$REPO_ROOT/checks/31-watch-and-take-over-live/lib.sh"
trap cleanup31 EXIT

j() { jq -nc "$@"; }

fake_start F
rdp_start R
watch_env "$(
  fake_toml fake "$F_PORT"
  rdp_toml dev-rdp "$R_PORT" "$R_CERT" dev-rdp-pw "$R_USER"
)"
secret dev-rdp-pw dev-rdp "$R_PASSWORD"

held() { # SID: the encoder's hold, from the dev stats
  dev_stats "$1" "$W/held.json"
  jq -r '.video.encode.held' "$W/held.json"
}
is_held() { [[ $(held "$1") == "$2" ]]; }
fake_has() { # LINE JQ_FILTER (over the events since LINE)
  tail -n "+$1" "$F_EVENTS" | jq -e -s "$2" >/dev/null
}
step_done() { # NAME JSON: the probe logged that step
  ev "$1" 'any(.[]; .type == "Step" and .step == $s)' --argjson s "$2"
}

call o1 session_open '{"target":"fake","open_key":"desk-1"}'
H=$(jq -er .sc.handle "$W/o1.json")
SID=$(sid_of "$H")
is_held "$SID" true || fail "the agent's encoder isn't held before a watcher: $(head -c 400 "$W/held.json")"

# --- 1. A V watcher ------------------------------------------------------------------------------
steps "$W/v1.script" \
  '{"wait_lease": {"state": "agent", "role": "viewer"}}' \
  '{"wait_video": 1}' \
  "{\"wait_file\": \"$W/c1.cue\", \"timeout_ms\": 120000}" \
  '{"wait_cursor": {"x": 1000, "y": 500}}' \
  '{"pointer": {"x": 50, "y": 50, "buttons": 1}}' \
  '{"pointer": {"x": 50, "y": 50, "buttons": 0}}' \
  "{\"wait_file\": \"$W/c2.cue\", \"timeout_ms\": 120000}" \
  '{"wait_lease": {"state": "person", "role": "controller"}}' \
  '{"pointer": {"x": 300, "y": 200, "buttons": 1}}' \
  '{"pointer": {"x": 300, "y": 200, "buttons": 0}}' \
  '{"keysym": {"keysym": 97, "down": true}}' \
  "{\"wait_file\": \"$W/c3.cue\", \"timeout_ms\": 120000}" \
  '{"wait_lease": {"state": "agent", "role": "viewer"}}' \
  '{"pointer": {"x": 400, "y": 400, "buttons": 1}}' \
  '{"pointer": {"x": 400, "y": 400, "buttons": 0}}' \
  "{\"wait_file\": \"$W/c4.cue\", \"timeout_ms\": 120000}" \
  '{"wait_lease": {"state": "person", "role": "controller"}}' \
  '{"close": true}'
pw_bg V1 "$H" "$W/v1.script"
VW=$(viewer_of V1)
wait_for 10 ev V1 'any(.[]; .type == "VideoFrame")' || fail "the watcher got no video: $(evs V1)"
ev V1 '.[0] | .type == "Joined" and .session_id == $h and .channel == 16 and .role == "viewer"' --arg h "$H" ||
  fail "the watcher's first message: $(evs V1)"
ev V1 'map(.type) as $t
  | ($t | index("Lease")) as $l
  | ([$t | to_entries[] | select(.value | IN("VideoConfig", "VideoFrame", "Display", "CursorShape", "CursorPosition")) | .key] | min) as $p
  | $l != null and $p != null and $l < $p
  and ([.[] | select(.type == "VideoFrame")][0].key == true)' ||
  fail "Lease must come before any picture or cursor message, and the first frame must be a key frame: $(evs V1)"
wait_for 3 is_held "$SID" false || fail "the encoder is still held while a V watcher watches: $(head -c 400 "$W/held.json")"
echo "ok: a V watcher joins by handle (Joined, then Lease, then a key frame); the encoder's hold lifts"

# --- 2. CursorPosition: the agent's drag ---------------------------------------------------------
path=$(jq -nc '[range(0; 64) | {x: (100 + (. * 900 / 63 | floor)), y: 500}]')
call drag act "$(j --arg h "$H" --argjson p "$path" '{handle: $h, space: "screen", return: "none",
  actions: [{type: "drag", path: $p, dwell_ms: 5}]}')"
jq -e '.is_error == false' "$W/drag.json" >/dev/null || fail "the agent's drag: $(head -c 600 "$W/drag.json")"
wait_for 3 ev V1 'any(.[]; .type == "CursorPosition" and .x == 1000 and .y == 500)' ||
  fail "the watcher never got the drag's last position: $(evs V1)"
ev V1 '[.[] | select(.type == "CursorPosition")] as $c
  | ($c | length) >= 3 and all($c[]; .y == 500 and .x >= 100 and .x <= 1000)
  and ($c | length) <= ((($c[-1].t_ms - $c[0].t_ms) / 33 | floor) + 2)
  and $c[-1].x == 1000' ||
  fail "CursorPosition over the drag (at most one per 33 ms, ending at 1000,500): $(jq -c 'select(.type == "CursorPosition")' "$W/V1/events.jsonl" | head -c 1500)"
steps "$W/v2.script" '{"wait_cursor": {"x": 1000, "y": 500}, "timeout_ms": 3000}' '{"close": true}'
pw V2 "$H" "$W/v2.script"
[[ $RC == 0 ]] || fail "a later watcher didn't get the last position: $(tail -c 600 "$W/V2.err")"
echo "ok: the drag's positions reach the watcher at most one per 33 ms, ending at its last; a joiner gets the last"

# --- 3. Input follows the lease ------------------------------------------------------------------
N=$(($(lines "$F_EVENTS") + 1))
cue c1
wait_for 10 ev V1 'any(.[]; .type == "Error" and .code == "not_controller")' ||
  fail "the viewer's pointer got no not_controller: $(evs V1)"
sleep 0.3
fake_has "$N" 'all(.[]; .type != "pointer" or .x != 50)' || fail "a viewer's pointer reached the fake desktop"
lease t1 "$H" take_over "$VW"
[[ $HTTP_STATUS == 200 ]] || fail "take_over: HTTP $HTTP_STATUS: $(cat "$W/t1.json")"
cue c2
wait_for 10 fake_has "$N" 'any(.[]; .type == "pointer" and .x == 300 and .y == 200 and .buttons == 1)
  and any(.[]; .type == "key" and .keysym == 97 and .down == true)' ||
  fail "the holder's click and key didn't reach the fake desktop: $(fake_since "$F_EVENTS" "$N" | head -c 800)"
lease h1 "$H" hand_back
[[ $HTTP_STATUS == 200 ]] || fail "hand_back: HTTP $HTTP_STATUS: $(cat "$W/h1.json")"
wait_for 1 fake_has "$N" 'any(.[]; .type == "key" and .keysym == 97 and .down == false)' ||
  fail "the holder's held key wasn't released at the hand-back"
call w1 wait_event "$(j --arg h "$H" '{handle: $h}')"
jq -e '.sc.event == "lease_returned" and .sc.lease == {"state": "agent", "epoch": 2}
    and (.sc.human_activity | .by == "dev" and .took_control == true and .key_presses == 1
      and .pointer_presses == 1 and .pastes == 0 and .job == null)' "$W/w1.json" >/dev/null ||
  fail "wait_event after the watcher's take-over: $(jq -c 'del(.images)' "$W/w1.json" | head -c 1000)"
cue c3
wait_for 10 step_done V1 '{"pointer": {"x": 400, "y": 400, "buttons": 0}}' || fail "the probe didn't send its last pointer: $(evs V1)"
sleep 0.3
fake_has "$N" 'all(.[]; .type != "pointer" or .x != 400)' || fail "a watcher's pointer reached the fake desktop after the hand-back"
echo "ok: a watcher drives only while it holds the lease; its held key is released at the hand-back; counts in wait_event"

# --- 4. The holder's Close releases the lease; the encoder is held again --------------------------
lease t2 "$H" take_over "$VW"
[[ $HTTP_STATUS == 200 ]] || fail "the second take_over: HTTP $HTTP_STATUS: $(cat "$W/t2.json")"
cue c4
pw_done V1 15 || fail "the watcher ended with $RC: $(tail -c 800 "$W/V1.err")"
sessions l1
jq -e --arg h "$H" '.items[] | select(.handle == $h) | .lease == {"state": "paused", "epoch": 4}' "$W/l1.json" >/dev/null ||
  fail "after the holder's Close: $(head -c 600 "$W/l1.json")"
wait_for 3 is_held "$SID" true || fail "the encoder isn't held once no V watcher is attached: $(head -c 400 "$W/held.json")"
lease h2 "$H" hand_back
lease_entries "$W/entries.json" "$H"
jq -e '. == [["take_over", "person", 1, "dev", null], ["hand_back", "agent", 2, "dev", null],
    ["take_over", "person", 3, "dev", null], ["released", "paused", 4, "dev", null], ["hand_back", "agent", 5, "dev", null]]' \
  "$W/entries.json" >/dev/null || fail "the session.lease entries: $(cat "$W/entries.json")"
echo "ok: the holder's Close leaves the lease paused; the encoder is held again"

# --- 5. rects, the agent's close, and unknown ids -----------------------------------------------
steps "$W/v3.script" '{"wait_lease": {"state": "agent", "role": "viewer"}}' '{"sleep_ms": 1500}' '{"close": true}'
pw V3 "$H" "$W/v3.script" --egress rects
[[ $RC == 0 ]] || fail "a rects watcher: $(tail -c 600 "$W/V3.err")"
ev V3 'any(.[]; .type == "Display" and .message == "Epoch") and all(.[]; .type != "VideoFrame")' ||
  fail "a rects watcher got no Epoch, or got video: $(evs V3)"
steps "$W/v4.script" '{"wait_closed": true, "timeout_ms": 20000}'
pw_bg V4 "$H" "$W/v4.script"
viewer_of V4 >/dev/null
call c1 session_close "$(j --arg h "$H" '{handle: $h}')"
pw_done V4 20 || fail "the watcher didn't end with the session: $RC: $(tail -c 600 "$W/V4.err")"
ev V4 'any(.[]; .type == "Closed" and .reason == "client_closed")' || fail "the watcher's Closed: $(evs V4)"
steps "$W/none.script" '{"close": true}'
pw U1 sh-000000000000000000000000 "$W/none.script" --expect-error unknown_session
[[ $RC == 0 ]] || fail "an unknown handle: $(cat "$W/U1.out" "$W/U1.err" | head -c 600)"
call s1 session_open '{"target":"dev-ssh","open_key":"desk-ssh"}'
HS=$(jq -er .sc.handle "$W/s1.json")
pw U2 "$HS" "$W/none.script" --expect-error unknown_session
[[ $RC == 0 ]] || fail "an ssh session's handle: $(cat "$W/U2.out" "$W/U2.err" | head -c 600)"
echo "ok: a rects watcher gets the display; the agent's close ends a watcher (client_closed); unknown and ssh handles refused"

# --- 6. An rdp agent session --------------------------------------------------------------------
call r1 session_open '{"target":"dev-rdp","open_key":"desk-rdp"}'
HR=$(jq -er .sc.handle "$W/r1.json")
steps "$W/v5.script" '{"wait_lease": {"state": "agent", "role": "viewer"}}' '{"wait_video": 1}' '{"close": true}'
pw V5 "$HR" "$W/v5.script"
[[ $RC == 0 ]] || fail "a V watcher of an rdp agent session: $(tail -c 600 "$W/V5.err")"
pw V6 "$HR" "$W/none.script" --egress rects --expect-error egress_unsupported
[[ $RC == 0 ]] || fail "a rects watcher of an rdp agent session: $(cat "$W/V6.out" "$W/V6.err" | head -c 600)"
call r2 session_close "$(j --arg h "$HR" '{handle: $h}')"
echo "ok: an rdp agent session is watched over V and refused over rects"
