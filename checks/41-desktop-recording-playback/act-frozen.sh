#!/usr/bin/env bash
# Gate 41: an agent's act while its desktop session's recording is frozen, black-box, with salsa
# serve --dev (`[recording] mode = "fail_closed"`, `freeze_after_s = 10`), a vnc testenv V as
# dev-vnc, and gate 30's desk.py as the agent, over MCP.
# - The spool stalled (the dev endpoint) and the screen changed with xdotool on V's display: once
#   the recorder says frozen, an act that moves the pointer to (50, 50) is a tool error
#   recording_behind, retryable, over MCP, and 503 recording_behind, retryable, over REST; V's
#   pointer isn't there; observe still returns an image.
# - Unstalled, once the recorder isn't frozen, the same act works and V's pointer is at (50, 50).
# - The recording's timeline (GET …/records) has `input paused: …`, then `input resumed`, and an
#   act call row for each act, in order: 200 (MCP answers a tool error with 200), 503 (REST), 200.
set -euo pipefail
source "$REPO_ROOT/checks/30-agent-desktops-observe-and-act/lib.sh"
source "$REPO_ROOT/checks/41-desktop-recording-playback/lib.sh"
trap cleanup30 EXIT

vnc_start V
desk_env "$(
  printf '[recording]\nmode = "fail_closed"\nfreeze_after_s = 10\n\n'
  vnc_toml dev-vnc "$V_PORT"
)"

v_pointer_at() { # X Y: V's X pointer is at (X, Y)
  local out
  out=$(x11 V xdotool getmouselocation --shell 2>/dev/null) || return 1
  grep -qx "X=$1" <<<"$out" && grep -qx "Y=$2" <<<"$out"
}
rec_state() { # JQ: the session's recorder counters satisfy JQ
  curl -sSk -o "$W/rec-state.json" "$SALSA_URL/api/dev/sessions/$SID/recording" &&
    jq -e "$1" "$W/rec-state.json" >/dev/null
}
stall() { # true|false
  local code
  code=$(curl -sSk -o "$RESP" -w '%{http_code}' -X POST -H 'Content-Type: application/json' \
    --data-binary "{\"stall\": $1}" "$SALSA_URL/api/dev/sessions/$SID/spool") || fail "the stall request failed"
  [[ $code == 200 ]] || fail "POST …/spool {stall: $1}: HTTP $code: $(head -c 300 "$RESP")"
}
MOVE='"space":"screen","return":"none","actions":[{"type":"move","x":50,"y":50}]'

dj open call session_open '{"target":"dev-vnc","open_key":"frozen-1"}'
H=$(jq -r .sc.handle "$W/open.json")
[[ $H != null && -n $H ]] || fail "session_open: $(head -c 400 "$W/open.json")"
SID=$(sid_of "$H")
x11 V xdotool mousemove 100 100
wait_for 5 rec_state '.pending_bytes == 0 and .frozen == false' ||
  fail "the recorder didn't settle before the stall: $(cat "$W/rec-state.json")"

# --- Frozen ------------------------------------------------------------------------------------------
stall true
x11 V xdotool type --delay 20 'echo stalled'
x11 V xdotool key Return
wait_for 20 rec_state '.frozen == true' || fail "input didn't freeze within 20 s of the stall: $(cat "$W/rec-state.json")"
dj held call act "{\"handle\":\"$H\",$MOVE}"
jq -e '.is_error == true and .sc.code == "recording_behind" and .sc.retryable == true' "$W/held.json" >/dev/null ||
  fail "act while frozen: $(head -c 600 "$W/held.json")"
dj rheld rest POST "/sessions/$H/act" "{$MOVE}"
jq -e '.status == 503 and .json.error.code == "recording_behind" and .json.error.retryable == true' \
  "$W/rheld.json" >/dev/null || fail "REST act while frozen: $(head -c 600 "$W/rheld.json")"
sleep 0.3
if v_pointer_at 50 50; then fail "a refused act moved V's pointer to (50, 50)"; fi
dj look call observe "{\"handle\":\"$H\"}"
jq -e '.is_error == false and (.images | length) >= 1' "$W/look.json" >/dev/null ||
  fail "observe while frozen: $(jq -c 'del(.images)' "$W/look.json")"
echo "ok: while frozen, act is recording_behind (retryable) and sends nothing; observe works"

# --- Resumed -----------------------------------------------------------------------------------------
stall false
wait_for 10 rec_state '.frozen == false' || fail "input didn't resume within 10 s: $(cat "$W/rec-state.json")"
dj moved call act "{\"handle\":\"$H\",$MOVE}"
jq -e '.is_error == false' "$W/moved.json" >/dev/null || fail "act after the resume: $(head -c 600 "$W/moved.json")"
wait_for 3 v_pointer_at 50 50 || fail "act after the resume didn't move V's pointer to (50, 50)"
dj close call session_close "{\"handle\":\"$H\"}"
echo "ok: resumed, the same act runs"

# --- The recording's timeline ---------------------------------------------------------------------------
wait_for 10 complete_rec "$SID" || fail "the agent's recording isn't complete"
records_get tl "$SID"
[[ $HTTP_STATUS == 200 ]] || fail "GET …/records: HTTP $HTTP_STATUS"
rec_py timeline "$W/tl.body" >/dev/null
jq -e '
  ([.[] | select(.kind == "mark") | .text]) as $marks
  | ([$marks | to_entries[] | select(.value | startswith("input paused: the recording was ")) | .key] | first) as $p
  | ([$marks | to_entries[] | select(.value == "input resumed") | .key] | last) as $r
  | $p != null and $r != null and $p < $r
  and ([.[] | select(.kind == "call" and .tool == "act") | .status] == [200, 503, 200])
  and ([.[] | select(.kind == "call")] | map(.tool) | .[0] == "session_open")' "$W/rec-timeline.out" >/dev/null ||
  fail "the timeline: $(head -c 1200 "$W/rec-timeline.out")"
echo ok
