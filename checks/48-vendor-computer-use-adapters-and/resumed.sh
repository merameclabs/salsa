#!/usr/bin/env bash
# shellcheck disable=SC2034  # HTTP_STATUS and LAST are read by gate 05's expect
# Gate 48: REST's Salsa-Resumed, black-box, as --dev's agent on an ssh
# session with idle_ttl_ms 1000 (each suspend is the log's `agent session idle for 1s; suspending
# it`).
# - The open has no header; the first job call after a suspend has `Salsa-Resumed: true`; the next
#   hasn't.
# - After a suspend, an MCP shell_run takes the flag (`resumed: true`); REST's next success hasn't it.
# - After a suspend, a failing fs_read (404) has no header; the next success has it.
# - After a suspend, session_open's reuse of the open_key (200) has it.
# - api/openapi.json defines components.headers.Salsa-Resumed and references it from the 2xx
#   responses of session_open and every agent {handle} operation but session_close, and from no
#   other (a person's own `/me/` operations on an agent session, agent_session_lease, aren't the
#   agent's calls, and a resume says nothing to them).
set -euo pipefail
source "$REPO_ROOT/checks/48-vendor-computer-use-adapters-and/lib.sh"
trap cleanup48 EXIT

api_h() { # METHOD PATH [BODY]: api, with the response's headers in $W/hdrs
  local args=(-sS -k -o "$RESP" -D "$W/hdrs" -w '%{http_code}' -X "$1")
  LAST="$1 $2"
  auth_headers "$1" "$API$2"
  args+=(-H "@$W/auth.h")
  if [[ $# -ge 3 ]]; then args+=(-H 'Content-Type: application/json' --data-binary "$3"); fi
  HTTP_STATUS=$(curl "${args[@]}" "$API$2") || fail "curl $LAST failed"
}
resumed() { tr -d '\r' <"$W/hdrs" | grep -ci '^salsa-resumed:' || true; }
says_resumed() { # WHAT
  tr -d '\r' <"$W/hdrs" | grep -qix 'salsa-resumed: true' || fail "$1: no Salsa-Resumed: true; headers: $(tr -d '\r' <"$W/hdrs" | head -20)"
  [[ $(resumed) == 1 ]] || fail "$1: Salsa-Resumed appears $(resumed) times"
}
silent() { # WHAT
  [[ $(resumed) == 0 ]] || fail "$1: a Salsa-Resumed header where none belongs: $(tr -d '\r' <"$W/hdrs" | grep -i salsa-resumed)"
}
suspends() { grep -c 'agent session idle for 1s; suspending it' "$SALSA_STATE/stderr" || true; }
# Counted anew at each try (a `test "$(suspends)" …` argument would be counted once).
suspends_reach() { (($(suspends) >= $1)); }
suspended() { # N: wait until the log has N suspends
  wait_for 30 suspends_reach "$1" || fail "the session didn't suspend a $1th time within 30 s"
}

jobs_env

api_h POST /sessions '{"target": "dev-ssh", "open_key": "res-1", "idle_ttl_ms": 1000}'
expect 201
silent "the open"
H=$(jq -r .handle "$RESP")

suspended 1
api_h POST "/sessions/$H/jobs" '{"cmd": "true", "login": false}'
expect 201
says_resumed "the first job call after a suspend"
api_h POST "/sessions/$H/jobs" '{"cmd": "true", "login": false}'
expect 201
silent "the next job call"
echo "ok: the first success after a suspend says it, the next doesn't"

suspended 2
dj mcp1 call shell_run "$(jq -nc --arg h "$H" '{handle: $h, cmd: "true", login: false}')"
jq -e '.is_error == false and .sc.resumed == true' "$W/mcp1.json" >/dev/null ||
  fail "MCP's shell_run after a suspend didn't say resumed: $(head -c 400 "$W/mcp1.json")"
api_h POST "/sessions/$H/jobs" '{"cmd": "true", "login": false}'
expect 201
silent "REST's call after MCP took the flag"
echo "ok: MCP and REST share the flag"

suspended 3
api_h POST "/sessions/$H/fs/read" '{"path": "/nonexistent/salsa-48"}'
expect 404 not_found false
silent "a failing first call after a suspend"
api_h POST "/sessions/$H/jobs" '{"cmd": "true", "login": false}'
expect 201
says_resumed "the first success after a failing call"
echo "ok: a failure keeps the flag for the next success"

suspended 4
api_h POST /sessions '{"target": "dev-ssh", "open_key": "res-1"}'
expect 200
[[ $(jq -r .handle "$RESP") == "$H" ]] || fail "the open_key's reuse gave another handle: $(head -c 300 "$RESP")"
says_resumed "session_open's reuse of a suspended session"
echo "ok: session_open's reuse says it"

jq -e '
  def ref: .headers["Salsa-Resumed"]["$ref"] == "#/components/headers/Salsa-Resumed";
  (.components.headers["Salsa-Resumed"].schema.enum == ["true"])
  and ([.paths | to_entries[] | .key as $p | .value | to_entries[]
        | select(.key | test("^(get|post|put|delete|patch)$")) | .value as $op
        | ($op.operationId) as $id
        | ($op.responses | to_entries | map(select(.key | test("^2"))) ) as $ok
        | if ($id == "session_open") or (($p | contains("{handle}")) and ($p | startswith("/me/") | not) and $id != "session_close")
          then ($ok | length > 0 and all(.value | ref))
          else ($ok | all(.value | ref | not)) end] | all)
' "$REPO_ROOT/api/openapi.json" >/dev/null ||
  fail "api/openapi.json doesn't define components.headers.Salsa-Resumed or reference it from exactly the 2xx responses of session_open and the {handle} operations but session_close"
echo "ok: the document"
