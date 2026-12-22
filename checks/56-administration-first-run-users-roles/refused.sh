#!/usr/bin/env bash
# Gate 56: every admin operation that api/openapi.json names is refused to a caller who isn't an
# admin, read from the document itself, so a later operation is checked with no edit here.
# - Login mode with Dex and no [admin] table: carol, granted admin, is an admin by [admin]'s
#   default; alice (ops) and the service principal ops-bot aren't.
# - Each operation under /admin/, with its path parameters filled, a body of {} and If-Match: *:
#   403 forbidden (problem details) to alice's browser session and to ops-bot's DPoP token.
# - Nothing is written: the audit log, `salsa user list --json`, `salsa target list --json` and
#   `salsa secret list --json` are the same after as before.
# shellcheck disable=SC2034  # CA is read by the sourced helpers (gate 13)
set -euo pipefail
source "$REPO_ROOT/checks/52-embeddable-viewer-the-client-library/lib.sh"
trap login_cleanup EXIT
SO=(-H 'Sec-Fetch-Site: same-origin')
JSONH=(-H 'Content-Type: application/json')

forbidden() { # FILE WHAT
  jq -e '.status == 403 and .code == "forbidden" and .type == "about:blank"' "$1" >/dev/null 2>&1 ||
    fail "$2: not a 403 forbidden problem: $(head -c 300 "$1")"
}
snapshot() { # NAME: what an admin operation could change
  tcli "$1-audit" audit list --json --limit 0
  tcli "$1-users" user list --json
  tcli "$1-targets" target list --json
  tcli "$1-secrets" secret list --json
  local f
  for f in audit users targets secrets; do
    want_rc "$1-$f" 0
    cat "$W/$1-$f.out"
  done >"$W/$1.snapshot"
}

PORT=$(held_port)
PUBLIC=https://localhost:$PORT
idp_start
login_config "$W/salsa.toml"
sshd_start
add_target dev-ssh ops
tcli grant-alice user grant alice@example.test ops
want_rc grant-alice 0
tcli grant-carol user grant carol@example.test admin
want_rc grant-carol 0
login_start "$W/salsa.toml"
URL=$PUBLIC
CA=$STATE/tls/cert.pem
principal ops-bot ops
sign_in "$W/alice.jar" alice@example.test
sign_in "$W/carol.jar" carol@example.test
req GET /api/v1/me -b "$W/carol.jar" "${SO[@]}"
jq -e '.admin == true' "$RESP" >/dev/null || fail "carol, granted admin with no [admin] table, isn't an admin: $(cat "$RESP")"
req GET /api/v1/me -b "$W/alice.jar" "${SO[@]}"
jq -e '.admin == false' "$RESP" >/dev/null || fail "alice is an admin: $(cat "$RESP")"

jq -r '.paths | to_entries[] | select(.key | startswith("/admin/")) | .key as $p | .value | to_entries[]
    | select(.value | type == "object" and has("operationId")) | "\(.key) \($p) \(.value.operationId)"' \
  "$REPO_ROOT/api/openapi.json" >"$W/ops"
n=$(wc -l <"$W/ops")
((n >= 11)) || fail "api/openapi.json names $n admin operations, want at least eleven"
snapshot before
i=0
while read -r method path op; do
  i=$((i + 1))
  p=$(sed -e 's#{name}#adm-none#g' -e 's#{id}#u-000000000000000000000000#g' -e 's#{path}#adm-none#g' -e 's#{template}#adm-none#g' <<<"$path")
  [[ $p != *"{"* ]] || fail "$op: a path parameter this check doesn't fill: $path"
  m=${method^^}
  extra=(-H 'If-Match: *')
  [[ $m == PUT || $m == POST || $m == PATCH ]] && extra+=("${JSONH[@]}" --data-binary '{}')
  req "$m" "/api/v1$p" -b "$W/alice.jar" "${SO[@]}" "${extra[@]}"
  [[ $HTTP_STATUS == 403 ]] || fail "$op as alice answered $HTTP_STATUS, want 403: $(head -c 300 "$RESP")"
  forbidden "$RESP" "$op as alice"
  hdrs "h-$i" "$W/ops-bot.json" "$m" "$URL/api/v1$p"
  call "op-$i" "$m" "$URL/api/v1$p" "$H" "${extra[@]}"
  [[ $HTTP_STATUS == 403 ]] || fail "$op as ops-bot answered $HTTP_STATUS, want 403: $(head -c 300 "$W/op-$i.body")"
  forbidden "$W/op-$i.body" "$op as ops-bot"
done <"$W/ops"
snapshot after
cmp -s "$W/before.snapshot" "$W/after.snapshot" ||
  fail "a refused admin operation changed something: $(diff "$W/before.snapshot" "$W/after.snapshot" | head -n 20)"
echo "ok: each of the $n admin operations api/openapi.json names is 403 to alice and to ops-bot, and nothing changed"
