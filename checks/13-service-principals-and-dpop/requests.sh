#!/usr/bin/env bash
# Gate 13: agent requests, with `salsa-dev agent headers` and curl.
# - Dev mode, on GET /api/v1/sessions:
#   - a token and a fresh proof answer 200;
#   - each refusal is 401 unauthenticated with its WWW-Authenticate, and logged as `request
#     refused` with its check and reason: no Authorization, a Bearer token, garbage, a changed
#     token, another server's token, no proof, another htm, another htu, iat ±75 s (±50 s pass),
#     ath wrong or missing, a proof by another key (a stolen token), the same proof twice;
#   - a foreign Origin is 403 forbidden before any token check.
# - /mcp: a token and a proof reach server/discover; no Authorization, a Bearer token and a stolen
#   token are 401 with JSON-RPC -32600 and their WWW-Authenticate; GET is still 405.
# - The dev probe needs a token and a proof too.
# - Login mode: a removed principal's token is refused (reason principal), though its proof is
#   fresh.
set -euo pipefail
source "$REPO_ROOT/checks/13-service-principals-and-dpop/lib.sh"
OTHER_PID=""
trap 'if [[ -n $OTHER_PID ]]; then kill -TERM "$OTHER_PID" 2>/dev/null || true; fi; login_cleanup' EXIT

W0='DPoP algs="ES256"'
WT='DPoP error="invalid_token", algs="ES256"'
WP='DPoP error="invalid_dpop_proof", algs="ES256"'

denied() { # NAME CHECK REASON WWW: call NAME was 401 unauthenticated with WWW, logged as CHECK REASON
  [[ $HTTP_STATUS == 401 ]] || fail "$LAST answered $HTTP_STATUS, want 401: $(head -c 300 "$W/$1.body")"
  api_error "$1" unauthenticated
  [[ $(www "$1") == "$4" ]] || fail "$LAST: WWW-Authenticate is '$(www "$1")', want '$4'"
  refused request "$2" "$3"
}
refuse() { # NAME CHECK REASON WWW HEADERS-ARGS...: headers for GET $S with HEADERS-ARGS, then the call
  local name=$1 check=$2 reason=$3 w=$4
  shift 4
  hdrs "$name" "$AF" GET "$S" "$@"
  mark
  call "$name" GET "$S" "$H"
  denied "$name" "$check" "$reason" "$w"
}
accept() { # NAME HEADERS-ARGS...: headers for GET $S with HEADERS-ARGS, and a 200
  local name=$1
  shift
  hdrs "$name" "$AF" GET "$S" "$@"
  call "$name" GET "$S" "$H"
  [[ $HTTP_STATUS == 200 ]] || fail "$LAST answered $HTTP_STATUS, want 200: $(head -c 300 "$W/$name.body")"
}
rpc_401() { # NAME WWW: call NAME was /mcp's 401: JSON-RPC -32600 with no id, and WWW
  [[ $HTTP_STATUS == 401 ]] || fail "$LAST answered $HTTP_STATUS, want 401: $(head -c 300 "$W/$1.body")"
  jq -e '.jsonrpc == "2.0" and .error.code == -32600 and (has("id") | not)' "$W/$1.body" >/dev/null ||
    fail "$LAST: want JSON-RPC -32600 without an id, got $(head -c 300 "$W/$1.body")"
  [[ $(www "$1") == "$2" ]] || fail "$LAST: WWW-Authenticate is '$(www "$1")', want '$2'"
}

# A token from another salsa serve --dev: each edge signs with its own keys.
OTHER=$W/other
mkdir -p "$OTHER"
: >"$OTHER/stdout"
"$SALSA_BIN" serve --dev --listen 127.0.0.1:0 --state-dir "$OTHER" --web-root "$REPO_ROOT/web/dist" \
  >"$OTHER/stdout" 2>"$OTHER/stderr" &
OTHER_PID=$!
for ((i = 0; i < 1000; i++)); do
  grep -q '"listening"' "$OTHER/stdout" 2>/dev/null && break
  alive "$OTHER_PID" || fail "the second salsa serve exited: $(tail -n 5 "$OTHER/stderr")"
  sleep 0.01
done
tok other "$OTHER/dev-agent.json"
answered other 200
OTHER_TOKEN=$(jq -r .body.access_token "$W/other.out")
kill -TERM "$OTHER_PID"
wait "$OTHER_PID" || true
OTHER_PID=""

dev_mode
S=$URL/api/v1/sessions
M=$URL/mcp

# A token and a fresh proof.
accept ok
jq -e '.sessions == []' "$W/ok.body" >/dev/null || fail "GET /api/v1/sessions: $(head -c 300 "$W/ok.body")"
OK_TOKEN=$TOKEN
CHANGED=$(python3 -I -c 'import sys; t = sys.argv[1]; print(t[:40] + ("B" if t[40] == "A" else "A") + t[41:])' "$OK_TOKEN")

# The token's checks.
mark
call none GET "$S" /dev/null
denied none token missing "$W0"
refuse bearer token scheme "$W0" --scheme Bearer
refuse garbage token malformed "$WT" --token garbage
refuse changed token signature "$WT" --token "$CHANGED"
refuse foreign token signature "$WT" --token "$OTHER_TOKEN"

# The proof's checks.
refuse noproof dpop missing "$WP" --proof none
refuse htm dpop htm "$WP" --htm POST
refuse htu dpop htu "$WP" --htu "$URL/api/v1/other"
refuse ahead dpop iat "$WP" --iat-offset 75
refuse behind dpop iat "$WP" --iat-offset -75
accept ahead-ok --iat-offset 50
accept behind-ok --iat-offset -50
refuse ath dpop ath "$WP" --ath wrong
refuse noath dpop claims "$WP" --ath none
refuse stolen dpop key "$WP" --token "$OK_TOKEN" --proof-key "$W/thief.pem"

# The same proof twice: the second is a replay.
accept once
mark
call twice GET "$S" "$H"
denied twice dpop replayed "$WP"

# A foreign Origin is refused before any token check.
hdrs origin "$AF" GET "$S"
call origin GET "$S" "$H" -H 'Origin: https://evil.example'
[[ $HTTP_STATUS == 403 ]] || fail "$LAST with a foreign Origin answered $HTTP_STATUS, want 403"
api_error origin forbidden
call origin-none GET "$S" /dev/null -H 'Origin: https://evil.example'
[[ $HTTP_STATUS == 403 ]] || fail "$LAST with a foreign Origin and no token answered $HTTP_STATUS, want 403"

# /mcp.
MCP_BODY='{"jsonrpc":"2.0","id":1,"method":"server/discover","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{},"io.modelcontextprotocol/clientInfo":{"name":"salsa-gate","version":"13"}}}}'
mcp=(-H 'Content-Type: application/json' -H 'Accept: application/json, text/event-stream'
  -H 'MCP-Protocol-Version: 2026-07-28' -H 'Mcp-Method: server/discover' --data-binary "$MCP_BODY")
hdrs m-ok "$AF" POST "$M"
call m-ok POST "$M" "$H" "${mcp[@]}"
[[ $HTTP_STATUS == 200 ]] && jq -e '.id == 1 and (.result | type == "object")' "$W/m-ok.body" >/dev/null ||
  fail "server/discover with a token and a proof: HTTP $HTTP_STATUS $(head -c 300 "$W/m-ok.body")"
mark
call m-none POST "$M" /dev/null "${mcp[@]}"
rpc_401 m-none "$W0"
refused request token missing
hdrs m-bearer "$AF" POST "$M" --scheme Bearer
call m-bearer POST "$M" "$H" "${mcp[@]}"
rpc_401 m-bearer "$W0"
hdrs m-stolen "$AF" POST "$M" --token "$OK_TOKEN" --proof-key "$W/thief.pem"
mark
call m-stolen POST "$M" "$H" "${mcp[@]}"
rpc_401 m-stolen "$WP"
refused request dpop key
call m-get GET "$M" /dev/null
[[ $HTTP_STATUS == 405 ]] || fail "GET /mcp answered $HTTP_STATUS, want 405"

# The dev probe: 401 without a token; with one, its handler answers (no such session).
P=$URL/api/dev/sessions/s-000000000000000000000000/probe
call p-none POST "$P" /dev/null -H 'Content-Type: application/json' --data-binary '{"op":"unshare"}'
[[ $HTTP_STATUS == 401 ]] || fail "the dev probe without a token answered $HTTP_STATUS, want 401"
hdrs p-ok "$AF" POST "$P"
call p-ok POST "$P" "$H" -H 'Content-Type: application/json' --data-binary '{"op":"unshare"}'
[[ $HTTP_STATUS == 404 ]] || fail "the dev probe with a token answered $HTTP_STATUS, want 404 (no such session)"
salsa_stop || fail "dev mode didn't stop cleanly"

# Login mode: a removed principal's token, with a fresh proof made before the removal.
login_mode
principal ci ops
AF=$W/ci.json
S=$URL/api/v1/sessions
accept l-ok
hdrs l-gone "$AF" GET "$S"
tcli rm-ci principal remove ci
want_rc rm-ci 0
mark
call l-gone GET "$S" "$H"
denied l-gone token principal "$WT"
echo ok
