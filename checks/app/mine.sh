#!/usr/bin/env bash
# A person's own agents' access through /api/v1/me/, black-box in login mode with the test IdP and
# sshd (gate 20's set-up: alice on dev-ssh and lab-ssh, bob on lab-ssh).
# - alice makes a connector token (connector_token_create): 201 with the token, once; her list holds
#   it without the token, with its agent; bob's list doesn't, and his revoke is 404. Bad members are
#   named (/tools, /targets). An Authorization header is 401: the operations take a sign-in alone.
# - The token works at /mcp; a session it opens is closed by alice's kill (agent_kill), which
#   answers once enforced, and its next call is agent_killed; alice's lift (agent_lift) lets it run.
# - A kill made with `salsa agent kill` (an admin's) is listed as not liftable, and alice's lift is
#   403; `salsa agent lift` lifts it.
# - alice revokes it (connector_token_revoke): its next call at /mcp is refused (401), and her list
#   is empty.
# - A consent's app is in app_list with its agent; app_revoke ends it (its client token refused).
# - Each change is audited as alice.
set -euo pipefail
source "$REPO_ROOT/checks/20-connector-tokens-runs-and-jobs/lib.sh"
trap cleanup19 EXIT

conn_env
export AU

me() { # WHO METHOD PATH [CURL ARGS...]: /api/v1/me/PATH with WHO's sign-in cookie, same-origin
  local cookie=$1 m=$2 p=$3
  shift 3
  req "$m" "/api/v1/me/$p" -H "Cookie: __Host-salsa_session=$cookie" -H 'Sec-Fetch-Site: same-origin' "$@"
}
want() { # STATUS [JQ FILTER WHAT]
  [[ $HTTP_STATUS == "$1" ]] || fail "$LAST answered $HTTP_STATUS, want $1: $(head -c 400 "$RESP")"
  [[ -z ${2:-} ]] || jq -e "$2" "$RESP" >/dev/null || fail "$LAST: $3: $(head -c 800 "$RESP")"
}
JSONH=(-H 'Content-Type: application/json')
enc() { jq -rn --arg s "$1" '$s | @uri'; }

# --- A connector token made, listed, and only alice's ---------------------------------------------------
me "$ALICE" POST connector-tokens "${JSONH[@]}" \
  --data-binary '{"name": "gate", "tools": ["sudo"], "targets": ["nope-ssh"], "ttl_s": 3600}'
want 400 '[.errors[].name] == ["/tools"]' "the bad tool named"
me "$ALICE" POST connector-tokens "${JSONH[@]}" \
  --data-binary '{"name": "gate", "tools": ["shell_run"], "targets": ["nope-ssh"], "ttl_s": 3600}'
want 400 '[.errors[].name] == ["/targets"]' "the target alice may not use named"
me "$ALICE" POST connector-tokens "${JSONH[@]}" \
  --data-binary '{"name": "gate", "tools": ["fs_read", "shell_run"], "targets": ["dev-ssh"], "ttl_s": 3600}'
want 201 '(.token | test("^salsa_ct_[A-Za-z0-9_-]{43}$")) and .tools == ["shell_run", "fs_read"]' "the token made"
T=$(jq -r .token "$RESP")
TID=$(jq -r .id "$RESP")
AGENT="$TID/for:$AU"
export AGENT TID
jq -e '.agent == $ENV.AGENT' "$RESP" >/dev/null || fail "the token's agent isn't $AGENT: $(cat "$RESP")"
printf '%s\n' "$T" >>"$W/tokens.txt"
me "$ALICE" GET connector-tokens
want 200 '.items | length == 1 and .[0].id == $ENV.TID and .[0].agent == $ENV.AGENT and .[0].killed == null' "alice's list"
if grep -qF -- "$T" "$RESP"; then fail "the token list holds the token"; fi
TAG=$(jq -r '.items[0].etag' "$RESP")
me "$BOB" GET connector-tokens
want 200 '.items == []' "bob's list is empty"
me "$BOB" DELETE "connector-tokens/$TID" -H 'If-Match: *'
want 404
me "$ALICE" DELETE "connector-tokens/$TID"
want 428
me "$ALICE" DELETE "connector-tokens/$TID" -H 'If-Match: "0"'
want 412
req GET /api/v1/me/connector-tokens -H "Authorization: Bearer $T"
want 401
echo "ok: a connector token made once, listed as alice's alone, and the operations take a sign-in alone"

# --- It works; a kill closes its session and refuses its calls; a lift lets them run --------------------
opj l1 mcp --token "$T" tools/list
jqe l1 '.status == 200 and ([.body.result.tools[].name] == ["session_open", "session_close", "shell_run", "fs_read"])'
opj o1 tool --token "$T" session_open '{"target": "dev-ssh", "open_key": "mine-1"}'
ok_tool o1
H1=$(jqr o1 .sc.handle)
me "$BOB" POST "agents/$(enc "$AGENT")/kill"
want 404
me "$ALICE" POST "agents/$(enc "$AGENT")/kill" "${JSONH[@]}" --data-binary '{"reason": "gate"}'
want 200 '.agent == $ENV.AGENT and .kind == "connector" and .reason == "gate" and .by_who == "alice@example.test"
  and (.done_at | type == "string") and .sessions == 1' "the kill, enforced"
opj r1 tool --token "$T" fs_read "{\"handle\": \"$H1\", \"path\": \"/etc/hostname\"}"
err_tool r1 agent_killed
me "$ALICE" GET connector-tokens
want 200 '.items[0].killed.liftable and .items[0].killed.reason == "gate" and .items[0].sessions == 0' "the kill listed"
me "$ALICE" POST "agents/$(enc "$AGENT")/lift"
want 204
opj o2 tool --token "$T" session_open '{"target": "dev-ssh", "open_key": "mine-2"}'
ok_tool o2
echo "ok: alice's kill closed the token's session and refused its call; her lift let it run"

# --- An admin's kill isn't alice's to lift --------------------------------------------------------------
tcli cli-kill agent kill "$AGENT" --reason admin
want_rc cli-kill 0
me "$ALICE" GET connector-tokens
want 200 '.items[0].killed.liftable == false and (.items[0].killed.by | startswith("cli:"))' "an admin's kill, not liftable"
me "$ALICE" POST "agents/$(enc "$AGENT")/lift"
want 403 '.code == "forbidden"' "alice's lift of an admin's kill"
tcli cli-lift agent lift "$AGENT"
want_rc cli-lift 0
echo "ok: an admin's kill is listed as not liftable, and alice's lift of it is refused"

# --- Revoked: its next call is refused ------------------------------------------------------------------
me "$ALICE" DELETE "connector-tokens/$TID" -H "If-Match: $TAG"
want 204
opj l2 mcp --token "$T" tools/list
jqe l2 '.status == 401'
me "$ALICE" GET connector-tokens
want 200 '.items == []' "alice's list after the revoke"
echo "ok: a revoked token is refused at its next call"

# --- A consent's app, listed and revoked ----------------------------------------------------------------
client_add mine-app --redirect-uri http://127.0.0.1/cb --display-name 'Mine App'
flow f1 "$ALICE" mine-app http://127.0.0.1:9/cb
[[ -n $TOKEN ]] || fail "the consent's flow gave no token: $(head -c 600 "$W/f1.json")"
APP_TOKEN=$TOKEN
me "$ALICE" GET apps
want 200 'any(.items[]; .client_id == "mine-app" and .name == "Mine App" and (.agent | endswith("/for:" + $ENV.AU)))' "the app listed"
G=$(jq -r '.items[] | select(.client_id == "mine-app") | .id' "$RESP")
GTAG=$(jq -r '.items[] | select(.client_id == "mine-app") | .etag' "$RESP")
me "$BOB" DELETE "apps/$G" -H 'If-Match: *'
want 404
me "$ALICE" DELETE "apps/$G" -H "If-Match: $GTAG"
want 204
me "$ALICE" GET apps
want 200 'all(.items[]; .client_id != "mine-app")' "the app gone"
opj l3 mcp --token "$APP_TOKEN" tools/list
jqe l3 '.status == 401'
echo "ok: a consent's app is listed with its agent, and revoked"

# --- Audited as alice -----------------------------------------------------------------------------------
audit_has connector_token.created "^$AU\$" "^$TID\$" 'true'
audit_has agent.killed "^$AU\$" "^$AGENT\$" '.reason == "gate"'
audit_has agent.lifted "^$AU\$" "^$AGENT\$" 'true'
audit_has connector_token.revoked "^$AU\$" "^$TID\$" 'true'
audit_has consent.revoked "^$AU\$" "^$G\$" 'true'
echo "ok: each change audited as alice"
