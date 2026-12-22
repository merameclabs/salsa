#!/usr/bin/env bash
# Gate 47: a sandbox target is its owner's alone, black-box, in login mode (in --dev only the dev
# agent authenticates) with two service principals, alpha and beta, on gate 13's helpers.
# - alpha registers sbx-a, an ssh sandbox at the test sshd over plain TCP: 201, and its row's owner
#   is alpha's id.
# - beta registering the same name is 409, its DELETE 404, and its session_open on it 404.
# - alpha's session on it runs a job; alpha's DELETE is 204.
# - beta then registers sbx-a, and `salsa agent kill` of alpha, whose jobs' records name sbx-a,
#   doesn't reach beta's sandbox: no kill session starts, and sbx-a is unreached.
# Connector tokens' and limited clients' refusals are registration_refuses_connector_tokens_and_limited_clients's.
set -euo pipefail
source "$REPO_ROOT/checks/13-service-principals-and-dpop/lib.sh"
trap cleanup EXIT

_sshd_once
STATE=$W/login
PORT=$(held_port)
PUBLIC=https://localhost:$PORT
fake_oidc "$W/login.toml" "$(printf '[dialer]\nallow_loopback = true\n\n[sandboxes]\ndomains = ["localhost"]\ncidrs = ["127.0.0.1/32", "::1/128"]')"
login_start "$W/login.toml"
URL=$PUBLIC
# shellcheck disable=SC2034  # gate 13's principal reads CA for the agent files it writes
CA=$STATE/tls/cert.pem
principal alpha
ALPHA=$SP
principal beta
sshd_allow sbx-a

req() { # NAME AF METHOD PATH [BODY]
  local name=$1 af=$2 m=$3 path=$4
  hdrs "$name-h" "$af" "$m" "$URL/api/v1$path"
  if [[ $# -ge 5 ]]; then
    call "$name" "$m" "$URL/api/v1$path" "$H" -H 'Content-Type: application/json' --data-binary "$5"
  else
    call "$name" "$m" "$URL/api/v1$path" "$H"
  fi
}
want() { # NAME STATUS [CODE]
  [[ $HTTP_STATUS == "$2" ]] || fail "$LAST: HTTP $HTTP_STATUS, want $2: $(head -c 400 "$W/$1.body")"
  if [[ $# -ge 3 ]]; then api_error "$1" "$3"; fi
}
BODY=$(jq -cn --arg u "tcp://127.0.0.1:$SSHD_PORT" --arg user "$SSHD_USER" --arg k "$SSHD_HOSTKEY" \
  '{name: "sbx-a", kind: "ssh", url: $u, user: $user, host_key_sha256: $k}')

req a1 "$W/alpha.json" POST /targets "$BODY"
want a1 201
"$SALSA_BIN" target list --json --state-dir "$STATE" >"$W/list.json"
jq -e --arg o "$ALPHA" '.targets[] | select(.name == "sbx-a") | .owner == $o and .source == "agent"' "$W/list.json" >/dev/null ||
  fail "sbx-a's row: $(jq -c '.targets[] | select(.name == "sbx-a")' "$W/list.json")"
echo "ok: alpha registered sbx-a, owned by $ALPHA"

req b1 "$W/beta.json" POST /targets "$BODY"
want b1 409 precondition_failed
req b2 "$W/beta.json" DELETE /targets/sbx-a
want b2 404 not_found
req b3 "$W/beta.json" POST /sessions '{"target": "sbx-a", "open_key": "b-1"}'
want b3 404 not_found
echo "ok: beta can't take, remove or open alpha's sandbox target"

req a2 "$W/alpha.json" POST /sessions '{"target": "sbx-a", "open_key": "a-1"}'
want a2 201
SH=$(jq -er .handle "$W/a2.body")
req a3 "$W/alpha.json" POST "/sessions/$SH/jobs" '{"cmd": "printf owned", "login": false}'
want a3 201
jq -e '.head == "owned"' "$W/a3.body" >/dev/null || fail "alpha's job on sbx-a: $(head -c 400 "$W/a3.body")"
req a5 "$W/alpha.json" POST "/sessions/$SH/jobs" '{"cmd": "sleep 20", "login": false, "yield_ms": 0}'
want a5 201
req a4 "$W/alpha.json" DELETE /targets/sbx-a
want a4 204
echo "ok: alpha's session on its sandbox runs a job, and alpha removes it"

req b4 "$W/beta.json" POST /targets "$BODY"
want b4 201
FROM=$(wc -l <"$STATE/stderr")
"$SALSA_BIN" agent kill "$ALPHA" --state-dir "$STATE" >"$W/kill.out" 2>&1 ||
  fail "salsa agent kill alpha: $(cat "$W/kill.out")"
grep -q "0 jobs stopped; couldn't reach sbx-a" "$W/kill.out" ||
  fail "alpha's kill reached beta's sbx-a: $(cat "$W/kill.out")"
if tail -n +"$((FROM + 1))" "$STATE/stderr" | grep -E 'adapter started|ssh certificate issued|dialed' >"$W/kill.log"; then
  fail "alpha's kill started a session on beta's sbx-a: $(cat "$W/kill.log")"
fi
echo "ok: alpha's kill doesn't reach beta's sbx-a, registered under its old target's name"
