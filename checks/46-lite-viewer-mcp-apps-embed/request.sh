#!/usr/bin/env bash
# Gate 46: request_human, black-box, in --dev, on the fake desktop and dev-ssh,
# as --dev's agent over MCP, with the person's watcher W (`probe watch`) and the page API.
# - A login request: created, pending, 600 s to expiry, the lease paused at epoch 1; act paused,
#   observe works; agent_session_list (GET /api/v1/me/agent-sessions) has the same request; W's
#   Lease carries it.
# - Asking again answers the same request (created false, the first reason kept).
# - W takes over (taken, no expiry) and hands back: wait_event says lease_returned, request done,
#   by dev, took_control true; the session's request is null, and W's newest Lease has none.
# - A 10 s request that no one takes: lease_returned with by null and request expired; the audit's
#   lease ops are request then expired.
# - A request handed back without a take-over: declined, took_control false.
# - While a person holds the lease, request_human is control_revoked.
# - Bad arguments are invalid_request; session.human_request entries are exact; an ssh session
#   takes a request too.
set -euo pipefail
source "$REPO_ROOT/checks/46-lite-viewer-mcp-apps-embed/lib.sh"
trap cleanup45 EXIT

RFC='^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$'
REASON='<b>Sign in</b> to the test bank'
fake_start F
watch_env "$(fake_toml fake "$F_PORT")"
call o1 session_open '{"target":"fake","open_key":"request-1"}'
H=$(jq -er .sc.handle "$W/o1.json")
steps "$W/w.script" '{"wait_key": 1, "timeout_ms": 15000}' "{\"wait_file\": \"$W/w.cue\", \"timeout_ms\": 120000}" '{"close": true}'
pw_bg WP "$H" "$W/w.script"
WV=$(viewer_of WP)
wait_for 15 ev WP 'any(.[]; .type == "VideoFrame" and .key)' || fail "the watcher saw no key frame: $(evs WP)"

# --- 1. A request -------------------------------------------------------------------------------
call r1 request_human "$(jq -nc --arg h "$H" --arg r "$REASON" '{handle: $h, kind: "login", reason: $r}')"
jq -e --arg r "$REASON" --arg rfc "$RFC" '.is_error == false and .sc.created == true
    and (.sc.request | keys_unsorted == ["id", "kind", "reason", "state", "created", "expires_at"]
      and (.id | test("^hr-[0-9a-f]{24}$")) and .kind == "login" and .reason == $r and .state == "pending"
      and (.created | test($rfc)) and (.expires_at | test($rfc))
      and ((.expires_at | fromdate) - (.created | fromdate)) == 600)
    and .sc.lease == {"state": "paused", "epoch": 1} and (.sc.step | startswith("1."))
    and (.sc.request.id as $id | .line | startswith("request=" + $id + " kind=login state=pending created=true lease=paused epoch=1 step=1."))' \
  "$W/r1.json" >/dev/null || fail "request_human: $(head -c 1200 "$W/r1.json")"
ID=$(jq -er .sc.request.id "$W/r1.json")
call a1 act "$(jq -nc --arg h "$H" '{handle: $h, actions: [{type: "click", x: 10, y: 10}], return: "none"}')"
jq -e '.is_error == true and .sc.code == "paused"' "$W/a1.json" >/dev/null || fail "act during the request: $(head -c 400 "$W/a1.json")"
call b1 observe "$(jq -nc --arg h "$H" '{handle: $h}')"
jq -e '.is_error == false' "$W/b1.json" >/dev/null || fail "observe during the request: $(head -c 400 "$W/b1.json")"
sessions s1
jq -e --arg h "$H" --slurpfile r "$W/r1.json" '[.items[] | select(.handle == $h)][0]
    | (keys_unsorted | .[-3:]) == ["request", "suspended", "suspended_reason"] and .request == $r[0].sc.request' "$W/s1.json" >/dev/null ||
  fail "agent_session_list's request: $(head -c 1200 "$W/s1.json")"
wait_for 10 ev WP '[.[] | select(.type == "Lease")] | last | .state == "paused" and .request == "login" and .reason == $r' --arg r "$REASON" ||
  fail "the watcher's Lease doesn't carry the request: $(evs WP)"
echo "ok: a login request pauses the session, shows in the page API and in the watcher's Lease"

# --- 2. Asking again ----------------------------------------------------------------------------
call r2 request_human "$(jq -nc --arg h "$H" '{handle: $h, kind: "captcha", reason: "something else"}')"
jq -e --arg id "$ID" --arg r "$REASON" '.is_error == false and .sc.created == false and .sc.request.id == $id
    and .sc.request.kind == "login" and .sc.request.reason == $r and .sc.lease.epoch == 1' "$W/r2.json" >/dev/null ||
  fail "a second request_human: $(head -c 800 "$W/r2.json")"
echo "ok: asking again answers the open request"

# --- 3. Taken, then done ------------------------------------------------------------------------
lease t1 "$H" take_over "$WV"
[[ $HTTP_STATUS == 200 ]] || fail "take_over: HTTP $HTTP_STATUS: $(cat "$W/t1.json")"
sessions s2
jq -e --arg h "$H" '[.items[] | select(.handle == $h)][0].request | .state == "taken" and .expires_at == null' "$W/s2.json" >/dev/null ||
  fail "the request after take_over: $(head -c 800 "$W/s2.json")"
lease h1 "$H" hand_back
[[ $HTTP_STATUS == 200 ]] || fail "hand_back: HTTP $HTTP_STATUS: $(cat "$W/h1.json")"
call w1 wait_event "$(jq -nc --arg h "$H" '{handle: $h}')"
jq -e --arg id "$ID" '.is_error == false and .sc.event == "lease_returned" and .sc.lease == {"state": "agent", "epoch": 3}
    and .sc.request == {"id": $id, "kind": "login", "state": "done"}
    and .sc.human_activity.by == "dev" and .sc.human_activity.took_control == true' "$W/w1.json" >/dev/null ||
  fail "wait_event after the hand-back: $(jq -c 'del(.images)' "$W/w1.json" | head -c 1200)"
sessions s3
jq -e --arg h "$H" '[.items[] | select(.handle == $h)][0].request == null' "$W/s3.json" >/dev/null ||
  fail "the request is still listed: $(head -c 800 "$W/s3.json")"
wait_for 10 ev WP '[.[] | select(.type == "Lease")] | last | .state == "agent" and (has("request") | not) and (has("reason") | not)' ||
  fail "the watcher's newest Lease still carries a request: $(evs WP)"
echo "ok: taken at the take-over, done at the hand-back; lease_returned names it"

# --- 4. Expired ---------------------------------------------------------------------------------
call r3 request_human "$(jq -nc --arg h "$H" '{handle: $h, kind: "2fa", reason: "Enter the code from the app", timeout_ms: 10000}')"
jq -e '.sc.created == true and .sc.lease == {"state": "paused", "epoch": 4}' "$W/r3.json" >/dev/null || fail "a 10 s request: $(head -c 600 "$W/r3.json")"
ID3=$(jq -er .sc.request.id "$W/r3.json")
call w2 wait_event "$(jq -nc --arg h "$H" '{handle: $h, timeout_ms: 25000}')"
jq -e --arg id "$ID3" '.sc.event == "lease_returned" and .sc.lease == {"state": "agent", "epoch": 5}
    and .sc.request == {"id": $id, "kind": "2fa", "state": "expired"}
    and .sc.human_activity.by == null and .sc.human_activity.took_control == false
    and (.line | contains(" by=null took_control=false "))' "$W/w2.json" >/dev/null ||
  fail "wait_event across the expiry: $(jq -c 'del(.images)' "$W/w2.json" | head -c 1200)"
lease_entries "$W/ops.json" "$H"
jq -e '.[-2:] == [["request", "paused", 4, "dev", null], ["expired", "agent", 5, "dev", null]]' "$W/ops.json" >/dev/null ||
  fail "the audit's lease ops: $(cat "$W/ops.json")"
echo "ok: a request no one takes expires; the lease returns with by null; the audit has request then expired"

# --- 5. Declined --------------------------------------------------------------------------------
call r4 request_human "$(jq -nc --arg h "$H" '{handle: $h, kind: "captcha", reason: "Solve the CAPTCHA"}')"
ID4=$(jq -er .sc.request.id "$W/r4.json")
lease h2 "$H" hand_back
call w3 wait_event "$(jq -nc --arg h "$H" '{handle: $h}')"
jq -e --arg id "$ID4" '.sc.event == "lease_returned" and .sc.request == {"id": $id, "kind": "captcha", "state": "declined"}
    and .sc.human_activity.by == "dev" and .sc.human_activity.took_control == false' "$W/w3.json" >/dev/null ||
  fail "a declined request: $(jq -c 'del(.images)' "$W/w3.json" | head -c 1200)"
echo "ok: a hand-back without a take-over declines the request"

# --- 6. While a person holds the lease ----------------------------------------------------------
lease t2 "$H" take_over "$WV"
call r5 request_human "$(jq -nc --arg h "$H" '{handle: $h, kind: "other", reason: "Help"}')"
jq -e '.is_error == true and .sc.code == "control_revoked"' "$W/r5.json" >/dev/null || fail "request_human while person: $(head -c 400 "$W/r5.json")"
lease h3 "$H" hand_back
echo "ok: request_human while a person holds the lease is control_revoked"

# --- 7. Bad arguments ---------------------------------------------------------------------------
LONG=$(printf 'x%.0s' {1..501})
for args in "$(jq -nc --arg h "$H" --arg r "$LONG" '{handle: $h, kind: "login", reason: $r}')" \
  "$(jq -nc --arg h "$H" '{handle: $h, kind: "login", reason: "line one\nline two"}')" \
  "$(jq -nc --arg h "$H" '{handle: $h, kind: "login", reason: ""}')" \
  "$(jq -nc --arg h "$H" '{handle: $h, kind: "sms", reason: "Read me the code"}')" \
  "$(jq -nc --arg h "$H" '{handle: $h, kind: "login", reason: "Sign in", timeout_ms: 9999}')"; do
  call bad request_human "$args"
  jq -e '.is_error == true and .sc.code == "invalid_request"' "$W/bad.json" >/dev/null ||
    fail "request_human $(head -c 200 <<<"$args"): $(head -c 400 "$W/bad.json")"
done
echo "ok: a reason of 501 bytes, with a newline, or empty, an unknown kind and a short timeout are invalid_request"

# --- 8. The audit, and an ssh session -----------------------------------------------------------
call o2 session_open '{"target":"dev-ssh","open_key":"request-2"}'
HS=$(jq -er .sc.handle "$W/o2.json")
call r6 request_human "$(jq -nc --arg h "$HS" '{handle: $h, kind: "login", reason: "Type the sudo password in job j1", timeout_ms: 60000}')"
jq -e '.sc.created == true and .sc.lease == {"state": "paused", "epoch": 1}' "$W/r6.json" >/dev/null ||
  fail "request_human on an ssh session: $(head -c 600 "$W/r6.json")"
lease h4 "$HS" hand_back
SID=$(sid_of "$H")
audit_entries "$W/audit.json"
jq -e --arg s "$SID" --arg h "$H" --arg r "$REASON" --arg i1 "$ID" --arg i3 "$ID3" --arg i4 "$ID4" '
  [.entries[] | select(.action == "session.human_request" and .subject == $s)] as $e
  | ($e | length) == 3 and all($e[]; .actor == "dev" and (.detail | keys_unsorted == ["handle", "request", "kind", "reason", "timeout_ms"]) and .detail.handle == $h)
  and ([$e[].detail | [.request, .kind, .reason, .timeout_ms]] == [[$i1, "login", $r, 600000],
       [$i3, "2fa", "Enter the code from the app", 10000], [$i4, "captcha", "Solve the CAPTCHA", 600000]])' \
  "$W/audit.json" >/dev/null || fail "the session.human_request entries: $(jq -c --arg s "$SID" '[.entries[] | select(.subject == $s)]' "$W/audit.json" | head -c 1500)"
echo "ok: session.human_request entries, exactly; an ssh session takes a request"

cue w
pw_done WP 15 || fail "the watcher ended with $RC: $(reason_of WP)"
for h in "$H" "$HS"; do call c1 session_close "$(jq -nc --arg h "$h" '{handle: $h}')"; done
