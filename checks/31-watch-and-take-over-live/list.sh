#!/usr/bin/env bash
# Gate 31: the live sessions of the caller's agents, in --dev, on the fake desktop and dev-ssh.
# - How they are reached: the contract's agent_session_list (GET /api/v1/me/agent-sessions) and
#   agent_session_lease (POST /api/v1/me/agent-sessions/{handle}/lease) are operations of
#   api/openapi.json with the `session` scheme (the lease also `dpop`); the old page's routes,
#   GET /api/agents/sessions and POST /api/agents/sessions/{handle}/lease, are in neither route
#   table and answer 404.
# - agent_session_list: exactly {"items", "next_cursor"}, one page (next_cursor null), newest
#   first; a desktop session's SESSION exactly (with `request`, null without an agent's request for
#   a person), with its watch id and no jobs; an ssh session's, with no watch id and its tty jobs
#   still running only (not a job without a terminal), each exactly, newest first, at most 8, a long
#   command cut to 199 characters and `…`.
# - A closed session leaves the list.
set -euo pipefail
source "$REPO_ROOT/checks/31-watch-and-take-over-live/lib.sh"
trap cleanup31 EXIT

RFC='^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$'

# 1. How they are reached: the contract's operations, and no route of the old page's.
"$SALSA_BIN" routes --json >"$W/routes.json" || fail "salsa routes --json failed"
"$SALSA_BIN" routes --dev --json >"$W/dev-routes.json" || fail "salsa routes --dev --json failed"
for f in routes dev-routes; do
  jq -e '(.routes | length) > 0 and all(.routes[]; .path | startswith("/api/agents/sessions") | not)' "$W/$f.json" >/dev/null ||
    fail "$f.json still has a route of /api/agents/sessions: $(jq -c '[.routes[] | select(.path | startswith("/api/agents"))]' "$W/$f.json")"
done
jq -e '.servers == [{"url": "/api/v1"}]
  and ([.paths | to_entries[] | .key as $p | .value | to_entries[]
      | select(.value | type == "object" and (.operationId == "agent_session_list" or .operationId == "agent_session_lease"))
      | [.value.operationId, (.key | ascii_upcase), $p, .value.security]]
    | sort == [["agent_session_lease", "POST", "/me/agent-sessions/{handle}/lease", [{"dpop": []}, {"session": []}]],
      ["agent_session_list", "GET", "/me/agent-sessions", [{"session": []}]]])' "$REPO_ROOT/api/openapi.json" >/dev/null ||
  fail "api/openapi.json's agent_session_list and agent_session_lease: $(jq -c '[.paths | to_entries[] | select(.key | startswith("/me/agent-sessions"))]' "$REPO_ROOT/api/openapi.json" | head -c 1200)"
echo "ok: agent_session_list and agent_session_lease are the contract's, by session (the lease also dpop); the old routes are gone"

fake_start F
watch_env "$(fake_toml fake "$F_PORT")"
page GET /api/agents/sessions
[[ $HTTP_STATUS == 404 ]] || fail "GET /api/agents/sessions: HTTP $HTTP_STATUS, want 404"
page POST /api/agents/sessions/sh-000000000000000000000000/lease '{"op":"pause"}'
[[ $HTTP_STATUS == 404 ]] || fail "POST /api/agents/sessions/{handle}/lease: HTTP $HTTP_STATUS, want 404"
echo "ok: the old routes answer 404"

# 2. An empty list.
sessions s0
jq -e '. == {"items": [], "next_cursor": null}' "$W/s0.json" >/dev/null || fail "the list with no session: $(cat "$W/s0.json")"

# 3. A desktop session, then an ssh session with jobs.
call d1 session_open '{"target":"fake","open_key":"list-d"}'
HD=$(jq -er .sc.handle "$W/d1.json")
sleep 1 # the two sessions' created differ, so newest first is one order
call s1 session_open '{"target":"dev-ssh","open_key":"list-s"}'
HS=$(jq -er .sc.handle "$W/s1.json")
call plain shell_run "$(jq -nc --arg h "$HS" '{handle: $h, cmd: "sleep 600", yield_ms: 0}')"
call j1 shell_run "$(jq -nc --arg h "$HS" '{handle: $h, cmd: "sleep 600", tty: true, cols: 100, rows: 30, yield_ms: 0}')"
J1=$(jq -er .sc.job "$W/j1.json")
sessions s1
jq -e --arg hd "$HD" --arg hs "$HS" --arg j1 "$J1" --arg rfc "$RFC" '
  (keys == ["items", "next_cursor"]) and .next_cursor == null and ([.items[].handle] == [$hs, $hd])
  and all(.items[]; keys_unsorted == ["handle", "agent", "agent_name", "target", "kind", "created", "lease", "watch", "jobs", "request", "suspended", "suspended_reason"]
    and (.created | test($rfc)) and .agent == "dev" and .agent_name == "dev" and .lease == {"state": "agent", "epoch": 0}
    and .request == null and .suspended == false and .suspended_reason == null)
  and (.items[1] | .target == "fake" and .kind == "vnc" and .watch == $hd and .jobs == [])
  and (.items[0] | .target == "dev-ssh" and .kind == "ssh" and .watch == null and (.jobs | length) == 1
    and (.jobs[0] | keys_unsorted == ["job", "command", "cols", "rows", "created", "watch"]
      and .job == $j1 and .command == "sleep 600" and .cols == 100 and .rows == 30
      and (.created | test($rfc)) and .watch == ($hs + "/" + $j1)))' "$W/s1.json" >/dev/null ||
  fail "the list: $(head -c 1500 "$W/s1.json")"
echo "ok: a desktop session and an ssh session, each exactly; the ssh session's tty job only"

# 4. At most 8 tty jobs, newest first; a long command cut. The list has those still running
# (one whose shell ended has nothing to watch), so each outlasts the list.
LONG="sleep 60; echo $(printf 'x%.0s' {1..300})"
for i in 2 3 4 5 6 7 8 9; do
  if [[ $i == 9 ]]; then cmd="$LONG"; else cmd="sleep 60 # job-$i"; fi
  call "j$i" shell_run "$(jq -nc --arg h "$HS" --arg c "$cmd" '{handle: $h, cmd: $c, tty: true, cols: 80, rows: 24, yield_ms: 0}')"
done
J9=$(jq -er .sc.job "$W/j9.json")
J2=$(jq -er .sc.job "$W/j2.json")
sessions s2
jq -e --arg hs "$HS" --arg j1 "$J1" --arg j2 "$J2" --arg j9 "$J9" --arg long "$LONG" '
  (.items[] | select(.handle == $hs) | .jobs) as $jobs
  | ($jobs | length) == 8 and $jobs[0].job == $j9 and $jobs[7].job == $j2
  and all($jobs[]; .job != $j1)
  and ($jobs[0].command | length) == 200 and ($jobs[0].command == ($long[:199] + "…"))' "$W/s2.json" >/dev/null ||
  fail "eight tty jobs: $(jq -c --arg hs "$HS" '.items[] | select(.handle == $hs) | .jobs' "$W/s2.json" | head -c 1500)"
echo "ok: the newest 8 tty jobs, newest first, with a long command cut to 200 characters"

# 5. A closed session leaves the list.
call c1 session_close "$(jq -nc --arg h "$HD" '{handle: $h}')"
sessions s3
jq -e --arg hs "$HS" '[.items[].handle] == [$hs]' "$W/s3.json" >/dev/null ||
  fail "after closing the desktop session: $(head -c 600 "$W/s3.json")"
call c2 session_close "$(jq -nc --arg h "$HS" '{handle: $h}')"
sessions s4
jq -e '. == {"items": [], "next_cursor": null}' "$W/s4.json" >/dev/null || fail "after closing both: $(head -c 600 "$W/s4.json")"
echo "ok: closed sessions leave the list"
