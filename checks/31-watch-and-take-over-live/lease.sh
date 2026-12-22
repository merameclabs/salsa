#!/usr/bin/env bash
# Gate 31: the input lease of an agent's desktop session, black-box, in --dev, on the fake desktop
# (1920 x 1080), whose log shows every input that reached it.
# - pause: the answer, a second pause changing nothing; acts are `paused` on MCP and REST and run
#   nothing, observe works; wait_event times out; the idle TTL doesn't suspend the session.
# - hand_back: the answer, a second changing nothing; wait_event's lease_returned (human_activity,
#   the observation, the step with E = 2, the line); an act with the old step is
#   precondition_failed and runs nothing, one with the new step runs.
# - The lease API's refusals (the contract's agent_session_lease, problem details): bodies (400,
#   naming the member), an unknown handle (404), a viewer that isn't watching (409).
# - take_over by a watcher (salsa-dev probe watch): every call is control_revoked (MCP and REST),
#   session_open's reuse and session_close too; wait_event's approval form isn't.
# - The revoke: an act holding Shift in a 5 s wait stops, Shift is released on the fake desktop,
#   and the act answers control_revoked.
# - The holder's Close releases the lease (paused); the watcher saw each Lease.
# - The audit's session.lease entries and the recording's lease marks, in order; the idle TTL
#   suspends the session once handed back.
set -euo pipefail
source "$REPO_ROOT/checks/31-watch-and-take-over-live/lib.sh"
trap cleanup31 EXIT

j() { jq -nc "$@"; }
RFC='^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$'
SHIFT=65505

fake_start F
watch_env "$(fake_toml fake "$F_PORT")"

want_lease() { # NAME HANDLE STATE EPOCH
  [[ $HTTP_STATUS == 200 ]] || fail "$1: HTTP $HTTP_STATUS: $(head -c 400 "$W/$1.json")"
  jq -e --arg h "$2" --arg s "$3" --argjson e "$4" '. == {"handle": $h, "lease": {"state": $s, "epoch": $e}, "request": null}' \
    "$W/$1.json" >/dev/null || fail "$1: want the lease $3 at epoch $4, got $(head -c 400 "$W/$1.json")"
}

refused() { # NAME CODE HANDLE
  jq -e --arg c "$2" '.is_error == true and .sc.code == $c and .sc.retryable == true' "$W/$1.json" >/dev/null ||
    fail "$1: want $2, got $(head -c 600 "$W/$1.json")"
  local who="taken over"
  [[ $2 == paused ]] && who="paused"
  jq -e --arg c "$2" --arg m "a person has $who session $3: call wait_event with only the handle to wait until they hand it back" \
    '.line == ("error code=" + $c + " retryable=true: " + $m)' "$W/$1.json" >/dev/null ||
    fail "$1: the line: $(jq -r .line "$W/$1.json")"
}

no_input_since() { # LINE WHAT
  local got
  got=$(fake_since "$F_EVENTS" "$1" | jq -c '[.[] | select(.type == "pointer" or .type == "key")]')
  [[ $got == "[]" ]] || fail "$2 reached the fake desktop: $got"
}

# --- 1. pause -----------------------------------------------------------------------------------
call o1 session_open '{"target":"fake","open_key":"lease-1","idle_ttl_ms":5000}'
H=$(jq -er .sc.handle "$W/o1.json")
OLD=$(jq -er .sc.step "$W/o1.json")
[[ $OLD =~ ^0\.[0-9]+\.0$ ]] || fail "the open's step is $OLD, want 0.F.0"
lease p1 "$H" pause
want_lease p1 "$H" paused 1
lease p2 "$H" pause
want_lease p2 "$H" paused 1
N=$(($(lines "$F_EVENTS") + 1))
call a1 act "$(j --arg h "$H" '{handle: $h, actions: [{type: "click", x: 100, y: 100}], return: "none"}')"
refused a1 paused "$H"
api POST "/sessions/$H/act" '{"actions":[{"type":"click","x":1,"y":1}],"return":"none"}'
expect 403 paused true
call ob1 observe "$(j --arg h "$H" '{handle: $h}')"
jq -e '.is_error == false and (.images | length) == 1' "$W/ob1.json" >/dev/null || fail "observe while paused: $(head -c 400 "$W/ob1.json")"
call w1 wait_event "$(j --arg h "$H" '{handle: $h, timeout_ms: 500}')"
jq -e '.is_error == false and .sc.event == "timeout" and .sc.lease == {"state": "paused", "epoch": 1}
    and .sc.human_activity == null and .sc.observation == null and .ms >= 400
    and (.line | startswith("event=timeout lease=paused epoch=1 by=null took_control=null key_presses=null pointer_presses=null pastes=null job=null frame=null image=null screen=null region=null cursor=null omitted=null settled=null events=null step="))' \
  "$W/w1.json" >/dev/null || fail "wait_event while paused: $(head -c 800 "$W/w1.json")"
sleep 6 # past the 5 s idle TTL: a paused session stays
call ob2 observe "$(j --arg h "$H" '{handle: $h}')"
jq -e '.is_error == false' "$W/ob2.json" >/dev/null || fail "the paused session ended: $(head -c 400 "$W/ob2.json")"
# An idle session suspends rather than ends; a paused one doesn't do either.
if grep -qE "$H.*suspending it" "$SALSA_STATE/stderr"; then fail "the paused session suspended"; fi
no_input_since "$N" "an act while paused"
echo "ok: pause; acts paused on MCP and REST, nothing ran; observe works; wait_event times out; no idle end"

# --- 2. hand_back -------------------------------------------------------------------------------
lease h1 "$H" hand_back
want_lease h1 "$H" agent 2
lease h2 "$H" hand_back
want_lease h2 "$H" agent 2
call w2 wait_event "$(j --arg h "$H" '{handle: $h}')"
jq -e --arg rfc "$RFC" '.is_error == false and .sc.event == "lease_returned" and .sc.lease == {"state": "agent", "epoch": 2}
    and (.sc.human_activity | keys_unsorted == ["by", "took_control", "revoked_at", "returned_at", "key_presses", "pointer_presses", "pastes", "job"]
      and .by == "dev" and .took_control == false and .key_presses == 0 and .pointer_presses == 0 and .pastes == 0
      and .job == null and (.revoked_at | test($rfc)) and (.returned_at | test($rfc)))
    and .sc.observation != null and (.images | length) == 1 and (.sc.step | test("^2\\.[0-9]+\\.0$"))
    and (.line | startswith("event=lease_returned lease=agent epoch=2 by=dev took_control=false key_presses=0 pointer_presses=0 pastes=0 job=null frame="))
    and (.sc.step as $s | .line | endswith(" step=" + $s))' "$W/w2.json" >/dev/null ||
  fail "wait_event after the hand-back: $(jq -c 'del(.images)' "$W/w2.json" | head -c 1200)"
NEW=$(jq -er .sc.step "$W/w2.json")
N=$(($(lines "$F_EVENTS") + 1))
call a2 act "$(j --arg h "$H" --arg s "$OLD" '{handle: $h, step: $s, actions: [{type: "click", x: 100, y: 100}], return: "none"}')"
jq -e --arg s "$OLD" '.is_error == true and .sc.code == "precondition_failed"
    and (.sc.message | startswith("step " + $s + " is from before the input lease changed"))' "$W/a2.json" >/dev/null ||
  fail "an act with the old step: $(head -c 600 "$W/a2.json")"
no_input_since "$N" "an act with an old step"
call a3 act "$(j --arg h "$H" --arg s "$NEW" '{handle: $h, step: $s, actions: [{type: "click", x: 100, y: 100}], return: "none"}')"
jq -e '.is_error == false and .sc.actions == 1' "$W/a3.json" >/dev/null || fail "an act with the new step: $(head -c 600 "$W/a3.json")"
wait_for 2 bash -c "tail -n +$N '$F_EVENTS' | jq -e -s 'any(.[]; .type == \"pointer\" and .buttons == 1)' >/dev/null" ||
  fail "the new step's click didn't reach the fake desktop"
echo "ok: hand_back; lease_returned with human_activity and the screen; the old step refused, the new one runs"

# --- 3. The lease API's refusals ----------------------------------------------------------------
# Each refused body, then the member its problem details name ("" is the whole body).
for refusal in '{"op":"take_over"} /viewer' '{"op":"pause","viewer":"x"} /viewer' '{"op":"bogus"} /op' \
  '{"op":"pause","x":1} /x' '[] ""' 'nope ""'; do
  read -r body member <<<"$refusal"
  if [[ $member == '""' ]]; then member=""; fi
  page POST "/api/v1/me/agent-sessions/$H/lease" "$body"
  [[ $HTTP_STATUS == 400 ]] || fail "lease body $body: HTTP $HTTP_STATUS, want 400: $(head -c 300 "$RESP")"
  jq -e --arg m "$member" '.status == 400 and .code == "invalid_request" and [.errors[] | [.in, .name]] == [["body", $m]]' \
    "$RESP" >/dev/null || fail "lease body $body: want invalid_request naming \"$member\": $(head -c 300 "$RESP")"
done
page POST "/api/v1/me/agent-sessions/$H/lease" "{\"op\":\"pause\",\"pad\":\"$(head -c 5000 /dev/zero | tr '\0' x)\"}"
[[ $HTTP_STATUS == 413 ]] || fail "a 5 KB lease body: HTTP $HTTP_STATUS, want 413"
jq -e '.status == 413 and .code == "invalid_request" and [.errors[] | [.in, .name]] == [["body", ""]]' "$RESP" >/dev/null ||
  fail "a 5 KB lease body: $(head -c 300 "$RESP")"
Z=sh-000000000000000000000000
lease n1 "$Z" pause
[[ $HTTP_STATUS == 404 ]] || fail "an unknown handle: HTTP $HTTP_STATUS, want 404"
jq -e --arg m "no session $Z of your agents" '.status == 404 and .code == "not_found" and .detail == $m' "$W/n1.json" >/dev/null ||
  fail "an unknown handle: $(head -c 300 "$W/n1.json")"
lease v0 "$H" take_over vw-not-watching
[[ $HTTP_STATUS == 409 ]] || fail "take_over by a viewer that isn't watching: HTTP $HTTP_STATUS, want 409"
jq -e --arg m "viewer vw-not-watching isn't watching session $H" '.status == 409 and .code == "precondition_failed" and .detail == $m' \
  "$W/v0.json" >/dev/null || fail "take_over by a viewer that isn't watching: $(head -c 300 "$W/v0.json")"
echo "ok: the lease API refuses bad bodies (400, 413), an unknown handle (404) and a viewer that isn't watching (409)"

# --- 4. take_over by a watcher ------------------------------------------------------------------
steps "$W/t1.script" '{"wait_lease": {"state": "agent", "role": "viewer"}}' "{\"wait_file\": \"$W/t1.cue\", \"timeout_ms\": 120000}"
pw_bg T1 "$H" "$W/t1.script"
V=$(viewer_of T1)
lease t1 "$H" take_over "$V"
want_lease t1 "$H" person 3
lease t2 "$H" take_over "$V"
want_lease t2 "$H" person 3
call ob3 observe "$(j --arg h "$H" '{handle: $h}')"
refused ob3 control_revoked "$H"
call a4 act "$(j --arg h "$H" '{handle: $h, actions: [{type: "click", x: 100, y: 100}], return: "none"}')"
refused a4 control_revoked "$H"
call cl1 session_close "$(j --arg h "$H" '{handle: $h}')"
refused cl1 control_revoked "$H"
call re1 session_open '{"target":"fake","open_key":"lease-1"}'
jq -e '.is_error == true and .sc.code == "control_revoked"' "$W/re1.json" >/dev/null ||
  fail "session_open's reuse during a take-over: $(head -c 600 "$W/re1.json")"
call wa1 wait_event "$(j --arg h "$H" '{handle: $h, approval_id: "ap-000000000000000000000000"}')"
jq -e '.is_error == true and .sc.code == "not_found"' "$W/wa1.json" >/dev/null ||
  fail "wait_event's approval form during a take-over: $(head -c 600 "$W/wa1.json")"
for op in "POST /sessions/$H/observe {}" "POST /sessions/$H/act {\"actions\":[{\"type\":\"wait\",\"ms\":0}]}" "DELETE /sessions/$H"; do
  read -r m p b <<<"$op"
  if [[ -n ${b:-} ]]; then api "$m" "$p" "$b"; else api "$m" "$p"; fi
  expect 403 control_revoked true
done
echo "ok: take_over; every call control_revoked on MCP and REST (reuse and close too); the approval form passes"

# --- 5. The revoke: an act in progress stops and lets go ---------------------------------------
lease h3 "$H" hand_back
want_lease h3 "$H" agent 4
call w3 wait_event "$(j --arg h "$H" '{handle: $h}')"
jq -e '.sc.event == "lease_returned" and .sc.human_activity.took_control == true and (.sc.step | startswith("4."))' \
  "$W/w3.json" >/dev/null || fail "wait_event after the second hand-back: $(jq -c 'del(.images)' "$W/w3.json" | head -c 800)"
S4=$(jq -er .sc.step "$W/w3.json")
N=$(($(lines "$F_EVENTS") + 1))
desk call act "$(j --arg h "$H" --arg s "$S4" '{handle: $h, step: $s, actions: [{type: "key_down", key: "shift"}, {type: "wait", ms: 5000}], return: "none"}')" \
  >"$W/held.json" 2>"$W/held.err" &
HELD=$!
key_seen() { # DOWN
  tail -n "+$N" "$F_EVENTS" | jq -e -s --argjson k "$SHIFT" --argjson d "$1" 'any(.[]; .type == "key" and .keysym == $k and .down == $d)' >/dev/null
}
wait_for 5 key_seen true || fail "the act's Shift never reached the fake desktop"
lease t3 "$H" take_over "$V"
want_lease t3 "$H" person 5
wait_for 1 key_seen false || fail "Shift wasn't released within 1 s of the take-over's answer"
wait "$HELD" || fail "desk.py's held act failed: $(tail -c 400 "$W/held.err")"
jq -e '.is_error == true and .sc.code == "control_revoked" and .ms < 4000' "$W/held.json" >/dev/null ||
  fail "the revoked act's answer: $(head -c 600 "$W/held.json")"
echo "ok: a take-over stops the act in its wait, releases Shift, and the act answers control_revoked"

# --- 6. The holder's Close releases the lease ---------------------------------------------------
cue t1
pw_done T1 15 || fail "the watcher ended with $RC: $(tail -c 600 "$W/T1.err")"
sessions l1
jq -e --arg h "$H" '.items[] | select(.handle == $h) | .lease == {"state": "paused", "epoch": 6}' "$W/l1.json" >/dev/null ||
  fail "after the holder's Close: $(head -c 600 "$W/l1.json")"
ev T1 '[.[] | select(.type == "Lease") | [.state, .role]]
  == [["agent", "viewer"], ["person", "controller"], ["agent", "viewer"], ["person", "controller"]]' ||
  fail "the watcher's Lease messages: $(evs T1)"
echo "ok: the holder's Close leaves the lease paused; the watcher heard each change"

# --- 7. The audit, the marks, and the idle TTL after the hand-back ------------------------------
lease h4 "$H" hand_back
want_lease h4 "$H" agent 7
SID=$(sid_of "$H")
lease_entries "$W/entries.json" "$H"
jq -e '. == [["pause", "paused", 1, "dev", null], ["hand_back", "agent", 2, "dev", null],
    ["take_over", "person", 3, "dev", null], ["hand_back", "agent", 4, "dev", null],
    ["take_over", "person", 5, "dev", null], ["released", "paused", 6, "dev", null],
    ["hand_back", "agent", 7, "dev", null]]' "$W/entries.json" >/dev/null ||
  fail "the session.lease entries: $(cat "$W/entries.json")"
jq -e --arg s "$SID" '[.entries[] | select(.action == "session.lease" and .subject == $s) | .detail | keys] | all(. == ["epoch", "handle", "job", "op", "state"])' \
  "$W/lease-audit.json" >/dev/null || fail "a session.lease entry's detail isn't exactly {handle, op, state, epoch, job}"
echo "ok: one session.lease entry per change, none for a no-op"
sleep 6.5 # the 5 s idle TTL runs again from the hand-back
# The idle TTL suspends the session, which ends its session id's recording; its handle stays for a
# resume.
idled() { grep -qE "$H.*agent desktop session idle for 5s; suspending it" "$SALSA_STATE/stderr"; }
wait_for 5 idled || fail "the session didn't suspend after its idle TTL from the hand-back: $(grep -E "$H" "$SALSA_STATE/stderr" | tail -c 600)"
complete() {
  "$SALSA_BIN" recording verify "$SID" --json --state-dir "$SALSA_STATE" >"$W/verify.json" 2>"$W/verify.err" &&
    jq -e '.ok == true and .state == "complete"' "$W/verify.json" >/dev/null
}
wait_for 10 complete || fail "the recording isn't complete: $(cat "$W/verify.json" "$W/verify.err" 2>/dev/null)"
"$SALSA_BIN" recording export "$SID" --format jsonl --state-dir "$SALSA_STATE" >"$W/rec.jsonl" ||
  fail "salsa recording export $SID --format jsonl failed"
jq -e -s '[.[] | select(.kind? == "event" and .event == "lease") | [.op, .state, .epoch, .by, .job]]
  == [["pause", "paused", 1, "dev", null], ["hand_back", "agent", 2, "dev", null],
    ["take_over", "person", 3, "dev", null], ["hand_back", "agent", 4, "dev", null],
    ["take_over", "person", 5, "dev", null], ["released", "paused", 6, "dev", null],
    ["hand_back", "agent", 7, "dev", null]]' "$W/rec.jsonl" >/dev/null ||
  fail "the recording's lease marks: $(jq -c 'select(.kind? == "event")' "$W/rec.jsonl" | head -c 1200)"
echo "ok: the recording holds the same marks; the idle TTL suspends the session once handed back"
