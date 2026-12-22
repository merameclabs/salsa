#!/usr/bin/env bash
# Gate 31: only the user an agent acts for watches and leases its sessions, black-box, in login
# mode, on gate 22's helpers. Alice's connector token runs a tty job on dev-ssh.
# - Alice's agent_session_list (GET /api/v1/me/agent-sessions) lists the session (her token's
#   agent id and name, the job's watch id); bob's lists nothing; no sign-in is 401.
# - Bob's lease (agent_session_lease, POST /api/v1/me/agent-sessions/{handle}/lease) and his
#   launches of the session's watch ids are 404, the same as for a session that doesn't exist; his
#   watcher is refused (unknown_session).
# - Alice watches the job (salsa-dev probe watch, with her cookie), takes over and hands back from
#   it; her pause and hand_back answer 200; the agent's wait_event names her as `by`.
set -euo pipefail
source "$REPO_ROOT/checks/22-kill-switch-budgets-and-rate-limits/lib.sh"
trap cleanup22 EXIT

j() { jq -nc "$@"; }

lpage() { # COOKIE METHOD PATH [BODY]: the page API as COOKIE's user; body in $RESP, status HTTP_STATUS
  local args=(-sS --cacert "$CA" -o "$RESP" -w '%{http_code}' -X "$2" -H "Origin: $PUBLIC" -H 'Sec-Fetch-Site: same-origin')
  if [[ -n $1 ]]; then args+=(-H "Cookie: __Host-salsa_session=$1"); fi
  if [[ $# -ge 4 ]]; then args+=(-H 'Content-Type: application/json' --data-binary "$4"); fi
  HTTP_STATUS=$(curl "${args[@]}" "$PUBLIC$3") || fail "curl $2 $3 failed"
}

probe() { # NAME COOKIE ID SCRIPT [ARGS...]: salsa-dev probe watch as COOKIE's user; status in RC
  local name=$1 cookie=$2 id=$3 script=$4
  shift 4
  RC=0
  "$DEV" probe watch --url "wss://localhost:${PUBLIC##*:}/swp" --insecure \
    --header "Cookie: __Host-salsa_session=$cookie" --header "Origin: $PUBLIC" --header 'Sec-Fetch-Site: same-origin' \
    --join "$id" --script "$script" --out "$W/$name" "$@" >"$W/$name.out" 2>"$W/$name.err" || RC=$?
}

conn_env
mint ta "$ALICE" watched shell_run,shell_write,wait_event dev-ssh
TA=$CT
PA=$(tp "$CT_ID" "$AU")
mj o1 call --token "$TA" session_open '{"target":"dev-ssh","open_key":"users-1"}'
complete o1
H=$(jq -er .sc.handle "$W/o1.json")
mj r1 call --token "$TA" shell_run "$(j --arg h "$H" '{handle: $h, cmd: "PS1=\"job$ \" bash --norc --noprofile -i",
  tty: true, cols: 80, rows: 24, yield_ms: 1000}')"
complete r1
J=$(jq -er .sc.job "$W/r1.json")

# 1. The lists.
lpage "$ALICE" GET /api/v1/me/agent-sessions
[[ $HTTP_STATUS == 200 ]] || fail "alice's list: HTTP $HTTP_STATUS"
jq -e --arg h "$H" --arg p "$PA" --arg w "$H/$J" '(keys == ["items", "next_cursor"]) and .next_cursor == null
  and ([.items[] | select(.handle == $h)] | length == 1
  and (.[0] | .agent == $p and .agent_name == "watched" and .kind == "ssh" and .jobs[0].watch == $w))' "$RESP" >/dev/null ||
  fail "alice's list: $(head -c 800 "$RESP")"
lpage "$BOB" GET /api/v1/me/agent-sessions
[[ $HTTP_STATUS == 200 ]] || fail "bob's list: HTTP $HTTP_STATUS"
jq -e '. == {"items": [], "next_cursor": null}' "$RESP" >/dev/null || fail "bob's list: $(head -c 800 "$RESP")"
lpage "" GET /api/v1/me/agent-sessions
[[ $HTTP_STATUS == 401 ]] || fail "the list without a session: HTTP $HTTP_STATUS, want 401"
jq -e '.code == "unauthenticated"' "$RESP" >/dev/null || fail "the list without a session: $(head -c 400 "$RESP")"
echo "ok: alice's list has her agent's session and its job; bob's has nothing; no session is 401"

# 2. Bob is refused, as for a session that doesn't exist.
for h in "$H" sh-000000000000000000000000; do
  lpage "$BOB" POST "/api/v1/me/agent-sessions/$h/lease" '{"op":"pause"}'
  [[ $HTTP_STATUS == 404 ]] || fail "bob's lease of $h: HTTP $HTTP_STATUS, want 404"
  jq -e --arg m "no session $h of your agents" '.code == "not_found" and .detail == $m' "$RESP" >/dev/null ||
    fail "bob's lease of $h: $(head -c 400 "$RESP")"
done
# A launch is the contract's launch_create.
for id in "$H/$J" "$H"; do
  lpage "$BOB" POST /api/v1/launches "$(j --arg id "$id" '{join: $id}')"
  [[ $HTTP_STATUS == 404 ]] || fail "bob's launch of $id: HTTP $HTTP_STATUS, want 404"
  jq -e '.code == "not_found"' "$RESP" >/dev/null || fail "bob's launch of $id: $(head -c 400 "$RESP")"
done
lpage "$ALICE" POST /api/v1/launches "$(j --arg id "$H/$J" '{join: $id}')"
[[ $HTTP_STATUS == 200 ]] || fail "alice's launch of $H/$J: HTTP $HTTP_STATUS: $(head -c 400 "$RESP")"
steps_file=$W/none.script
printf '%s\n' '{"close": true}' >"$steps_file"
probe B1 "$BOB" "$H/$J" "$steps_file" --expect-error unknown_session
[[ $RC == 0 ]] || fail "bob's watcher wasn't refused: $(cat "$W/B1.out" "$W/B1.err" | head -c 600)"
echo "ok: bob's lease, launches and watcher are refused as for nothing there"

# 3. Alice watches, takes over and hands back.
printf '%s\n' '{"wait_lease": {"state": "agent", "role": "viewer"}}' '{"wait": "job$"}' '{"lease": "take_over"}' \
  '{"wait_lease": {"state": "person", "role": "controller"}}' '{"type": "echo alice-was-here\r"}' \
  '{"wait": "alice-was-here"}' '{"lease": "hand_back"}' '{"wait_lease": {"state": "agent", "role": "viewer"}}' \
  '{"close": true}' >"$W/a1.script"
probe A1 "$ALICE" "$H/$J" "$W/a1.script"
[[ $RC == 0 ]] || fail "alice's watch: $(tail -c 800 "$W/A1.err")"
mj w1 call --token "$TA" wait_event "$(j --arg h "$H" '{handle: $h}')"
complete w1
jq -e --arg u "$AU" --arg j "$J" '.sc.event == "lease_returned" and .sc.lease == {"state": "agent", "epoch": 2}
  and .sc.human_activity.by == $u and .sc.human_activity.took_control == true and .sc.human_activity.job == $j' "$W/w1.json" >/dev/null ||
  fail "wait_event after alice's hand-back: $(head -c 800 "$W/w1.json")"
lpage "$ALICE" POST "/api/v1/me/agent-sessions/$H/lease" '{"op":"pause"}'
jq -e --arg h "$H" '. == {"handle": $h, "lease": {"state": "paused", "epoch": 3}, "request": null}' "$RESP" >/dev/null ||
  fail "alice's pause: HTTP $HTTP_STATUS: $(head -c 400 "$RESP")"
mj r2 call --token "$TA" shell_run "$(j --arg h "$H" '{handle: $h, cmd: "true"}')"
tool_err r2 paused
lpage "$ALICE" POST "/api/v1/me/agent-sessions/$H/lease" '{"op":"hand_back"}'
jq -e --arg h "$H" '. == {"handle": $h, "lease": {"state": "agent", "epoch": 4}, "request": null}' "$RESP" >/dev/null ||
  fail "alice's hand_back: HTTP $HTTP_STATUS: $(head -c 400 "$RESP")"
echo "ok: alice watches her agent's job, takes over and hands back; her pause holds the agent's run"
