#!/usr/bin/env bash
# A lost connection suspends an agent's session instead of failing it, black-box, as --dev's agent:
# an ssh sandbox target behind `testenv wsproxy` (wanting a token) and websocat, to the test sshd,
# as E2B's are reached.
# - The front drops every connection it relays (SIGUSR1), as a sandbox paused by its provider does:
#   the session suspends (the log, its adapter gone, session.closed `suspended`), its idle timer
#   far off.
# - The next shell_run reconnects it through the front: it runs, says resumed, a new session id
#   with the same handle in session.opened. No call answers session_expired.
# - A job started before the drop is read after it.
# - A vnc sandbox target behind its own front and websockify: the drop suspends its desktop; an act
#   from before is stale_observation, and the next observe reconnects it and says resumed; dropped
#   again, a REST act with no observe before it reconnects it.
# - A person's list of their agents' sessions (GET /me/agent-sessions, the Inbox's) says why each
#   suspended: `lost`, and `null` once it reconnected.
set -euo pipefail
source "$REPO_ROOT/checks/47-ephemeral-targets-rfb-ssh-over/lib.sh"
trap cleanup47 EXIT

TOKEN=tok-$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')
HEADER=e2b-traffic-access-token
sshd_start
websocat_start WS "$SSHD_PORT"
wsproxy_start PS --to "127.0.0.1:$WS_PORT" --require-header "$HEADER=$TOKEN"
vnc_start V
websockify_start WV "$V_PORT"
wsproxy_start PV --to "127.0.0.1:$WV_PORT" --require-header "$HEADER=$TOKEN"
ws_env "$(sandboxes_toml 120)"
sshd_allow sbx-l1
rest r1 POST /targets "$(jq -cn --arg u "wss://localhost:$PS_PORT/" --arg user "$SSHD_USER" --arg k "$SSHD_HOSTKEY" \
  --arg p "$PS_PIN" --arg h "$HEADER" --arg t "$TOKEN" \
  '{name: "sbx-l1", kind: "ssh", url: $u, user: $user, host_key_sha256: $k, cert_sha256: $p, headers: {($h): $t}}')"
status_is r1 201
rest r2 POST /targets "$(jq -cn --arg u "wss://localhost:$PV_PORT/websockify" --arg p "$PV_PIN" --arg h "$HEADER" \
  --arg t "$TOKEN" '{name: "sbx-l2", kind: "vnc", url: $u, cert_sha256: $p, headers: {($h): $t}}')"
status_is r2 201
j() { jq -cn "$@"; }
dropped() { # NAME N: front NAME has dropped N connections, each logged `dropped: true`
  wslog "$1" --argjson n "$2" '[.[] | select(.dropped == true)] | length >= $n'
}
listed() { # HANDLE: why GET /me/agent-sessions says HANDLE is suspended, `connected` when it isn't
  # As the dev's browser asks it: no Authorization, its sign-in session (--dev's).
  local code
  code=$(curl -sS -k -H 'Sec-Fetch-Site: same-origin' -o "$W/me.json" -w '%{http_code}' "$SALSA_URL/api/v1/me/agent-sessions") ||
    code=000
  [[ $code == 200 ]] || { echo "HTTP $code: $(head -c 400 "$W/me.json")"; return; }
  jq -r --arg h "$1" '[.items[] | select(.handle == $h)] | first // {}
    | if .suspended == true and (.suspended_reason | type) == "string" then .suspended_reason
      elif .suspended == false and .suspended_reason == null then "connected"
      else "unlisted or inconsistent: \(.)" end' "$W/me.json"
}

# --- 1. The drop suspends it; the next call reconnects -------------------------------------------
call o1 session_open '{"target": "sbx-l1", "open_key": "l-1", "idle_ttl_ms": 600000}'
ok o1
H=$(jq -er .sc.handle "$W/o1.json")
call j1 shell_run "$(j --arg h "$H" '{handle: $h, cmd: "printf before", login: false}')"
ok j1
S1=$(sid_of "$H")
P1=$(adapter_of "$S1")
kill -USR1 "$PS_PID"
wait_for 10 dropped PS 1 || fail "wsproxy dropped no connection: $(tail -c 600 "$PS_LOG")"
wait_for 10 suspended "$H" || fail "$H didn't suspend when its connection dropped: $(grep -F "$H" "$SALSA_STATE/stderr" | tail -n 5)"
grep -F "$H" "$SALSA_STATE/stderr" | grep -q 'lost its connection' ||
  fail "no 'lost its connection' line for $H: $(grep -F "$H" "$SALSA_STATE/stderr" | tail -n 5)"
wait_for 10 gone "$P1" || fail "the dropped session's adapter ($P1) still runs"
[[ $(closed_reason "$S1") == suspended ]] || fail "session.closed for $S1: '$(closed_reason "$S1")'"
[[ $(listed "$H") == lost ]] || fail "GET /me/agent-sessions for the dropped $H: $(listed "$H")"
call j2 shell_run "$(j --arg h "$H" '{handle: $h, cmd: "printf after", login: false}')"
ok j2
jq -e '.sc.head == "after" and .sc.resumed == true and (.line | endswith(" resumed=true"))' "$W/j2.json" >/dev/null ||
  fail "the call after the drop: $(jq -c '{sc, line}' "$W/j2.json")"
mapfile -t sids < <(opened_sids "$H")
((${#sids[@]} == 2)) && [[ ${sids[1]} != "$S1" ]] || fail "session.opened for $H: ${sids[*]}"
[[ $(listed "$H") == connected ]] || fail "GET /me/agent-sessions for the reconnected $H: $(listed "$H")"
echo "ok: a dropped connection suspends the session, listed as lost; the next shell_run reconnects it (resumed, a new session id)"

# --- 2. A job across a drop ----------------------------------------------------------------------
call j3 shell_run "$(j --arg h "$H" '{handle: $h, cmd: "sleep 1; printf survived", login: false, yield_ms: 0}')"
ok j3
J3=$(jq -er .sc.job "$W/j3.json")
kill -USR1 "$PS_PID"
wait_for 10 suspended "$H" 2 || fail "$H didn't suspend at the second drop"
call w1 wait_event "$(j --arg h "$H" --arg job "$J3" '{handle: $h, job: $job, timeout_ms: 10000}')"
ok w1
jq -e '.sc.resumed == true and (((.sc.head // "") + (.sc.tail // "")) | contains("survived"))' "$W/w1.json" >/dev/null ||
  fail "the job across the drop: $(head -c 600 "$W/w1.json")"
echo "ok: a job started before a drop is read after it"

# --- 3. A desktop ---------------------------------------------------------------------------------
call o2 session_open '{"target": "sbx-l2", "open_key": "l-2", "idle_ttl_ms": 600000}'
ok o2
H2=$(jq -er .sc.handle "$W/o2.json")
STEP=$(jq -er .sc.step "$W/o2.json")
S2=$(sid_of "$H2")
kill -USR1 "$PV_PID"
wait_for 10 dropped PV 1 || fail "wsproxy PV dropped no connection: $(tail -c 600 "$PV_LOG")"
wait_for 10 suspended "$H2" || fail "the desktop $H2 didn't suspend when its connection dropped: $(grep -F "$H2" "$SALSA_STATE/stderr" | tail -n 5)"
[[ $(closed_reason "$S2") == suspended ]] || fail "session.closed for $S2: '$(closed_reason "$S2")'"
[[ $(listed "$H2") == lost ]] || fail "GET /me/agent-sessions for the dropped desktop $H2: $(listed "$H2")"
call a1 act "$(j --arg h "$H2" --arg s "$STEP" '{handle: $h, step: $s, actions: [{type: "click", x: 10, y: 10}], return: "none"}')"
failed_with a1 stale_observation
call b1 observe "$(j --arg h "$H2" '{handle: $h}')"
ok b1
jq -e '.sc.resumed == true and (.images | length) == 1' "$W/b1.json" >/dev/null ||
  fail "the observe after the drop: $(jq -c '{sc, line, images: (.images | length)}' "$W/b1.json")"
# Over REST, an act is the next call, with no observe before it.
kill -USR1 "$PV_PID"
wait_for 10 suspended "$H2" 2 || fail "the desktop $H2 didn't suspend at the second drop"
rest r3 POST "/sessions/$H2/act" '{"actions": [{"type": "wait", "ms": 0}], "return": "none"}'
status_is r3 200
echo "ok: a dropped desktop suspends; an act from before is stale, the next observe reconnects it, and so does a REST act"

if grep -l '"session_expired"' "$W"/[ojwabr][0-9].json 2>/dev/null; then fail "a call answered session_expired"; fi
echo ok
