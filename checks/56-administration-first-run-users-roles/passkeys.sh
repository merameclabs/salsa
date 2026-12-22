#!/usr/bin/env bash
# Gate 56: a person's passkeys through the API, black-box, with curl as a browser sends its
# requests. Registering one needs an authenticator, which the e2e suite's Chromium has; this checks
# everything around it.
# - Login mode, alice signed in through Dex: her list is empty, problem details for every refusal,
#   and Cache-Control: no-store on every answer. GET takes Sec-Fetch-Site none; each POST and DELETE
#   needs same-origin.
# - A registration's options name her email and ask for a discoverable credential; a create with a
#   ceremony that isn't hers, or a body that isn't the shape, is 400 at its pointer; 413 over the
#   limit; a delete needs If-Match (428), and an unknown passkey is 404.
# - A sign-in older than 600 s may not add a passkey (403), at the start and at the create.
# - A service principal's DPoP token gets 401 (session alone); --dev's browser, which isn't a person
#   who signs in, gets 403.
# - No ceremony id is in the log.
# shellcheck disable=SC2034  # CA is read by the sourced helpers (gate 13)
set -euo pipefail
source "$REPO_ROOT/checks/52-embeddable-viewer-the-client-library/lib.sh"
trap login_cleanup EXIT
SO=(-H 'Sec-Fetch-Site: same-origin')
JSONH=(-H 'Content-Type: application/json')
P=/api/v1/me/passkeys

problem() { # STATUS CODE [POINTER]: the last answer is RFC 9457 problem details, with no-store
  [[ $HTTP_STATUS == "$1" ]] || fail "$LAST answered $HTTP_STATUS, want $1: $(head -c 400 "$RESP")"
  [[ $(header content-type) == application/problem+json* ]] ||
    fail "$LAST: Content-Type '$(header content-type)', want application/problem+json"
  [[ $(header cache-control) == *no-store* ]] || fail "$LAST: Cache-Control '$(header cache-control)', want no-store"
  jq -e --arg c "$2" --argjson s "$1" --arg p "${3:-}" '.status == $s and .code == $c
    and ($p == "" or any(.errors[]?; .name == $p))' "$RESP" >/dev/null ||
    fail "$LAST: not a $1 $2 problem${3:+ naming $3}: $(head -c 400 "$RESP")"
}
ok() { # STATUS
  [[ $HTTP_STATUS == "$1" ]] || fail "$LAST answered $HTTP_STATUS, want $1: $(head -c 400 "$RESP")"
  [[ $(header cache-control) == *no-store* ]] || fail "$LAST: Cache-Control '$(header cache-control)', want no-store"
}

# 1. Login mode, alice.
PORT=$(held_port)
PUBLIC=https://localhost:$PORT
idp_start
login_config "$W/salsa.toml"
tcli grant-alice user grant alice@example.test ops
want_rc grant-alice 0
login_start "$W/salsa.toml"
URL=$PUBLIC
CA=$STATE/tls/cert.pem
sign_in "$W/alice.jar" alice@example.test
A=(-b "$W/alice.jar")

req GET "$P" "${A[@]}" "${SO[@]}"
ok 200
jq -e '. == {"items": [], "next_cursor": null}' "$RESP" >/dev/null || fail "alice's passkeys: $(cat "$RESP")"
req GET "$P" "${A[@]}" -H 'Sec-Fetch-Site: none'
ok 200
req GET "$P?bogus=1" "${A[@]}" "${SO[@]}"
problem 400 invalid_request
for m in "POST $P/registrations" "POST $P" "DELETE $P/pk-000000000000000000000000"; do
  read -r method path <<<"$m"
  req "$method" "$path" "${A[@]}" -H 'Sec-Fetch-Site: cross-site' -H 'If-Match: *' "${JSONH[@]}" --data-binary '{}'
  problem 403 forbidden
done
echo "ok: alice's list; GET with none; a query's 400; each write cross-site 403"

req POST "$P/registrations" "${A[@]}" "${SO[@]}"
ok 200
jq -e '(keys == ["ceremony", "publicKey"]) and (.ceremony | test("^[A-Za-z0-9_-]{43}$"))
    and .publicKey.rp.id == "localhost" and .publicKey.user.name == "alice@example.test"
    and .publicKey.authenticatorSelection.residentKey == "required"
    and .publicKey.authenticatorSelection.userVerification == "required"' "$RESP" >/dev/null ||
  fail "alice's registration options: $(head -c 600 "$RESP")"
CEREMONY=$(jq -r .ceremony "$RESP")
req POST "$P" "${A[@]}" "${SO[@]}" "${JSONH[@]}" --data-binary "$(jq -cn '{ceremony: ("x" * 43), credential: {}}')"
problem 400 invalid_request /ceremony
req POST "$P" "${A[@]}" "${SO[@]}" "${JSONH[@]}" --data-binary '{"ceremony": 1, "credential": {}}'
problem 400 invalid_request /ceremony
req POST "$P" "${A[@]}" "${SO[@]}" "${JSONH[@]}" --data-binary "$(jq -cn --arg c "$CEREMONY" '{ceremony: $c}')"
problem 400 invalid_request /credential
req POST "$P" "${A[@]}" "${SO[@]}" "${JSONH[@]}" \
  --data-binary "$(jq -cn --arg p "$(head -c 70000 /dev/zero | tr '\0' a)" '{ceremony: $p, credential: {}}')"
problem 413 invalid_request
req POST "$P" "${A[@]}" "${SO[@]}" "${JSONH[@]}" --data-binary "$(jq -cn --arg c "$CEREMONY" '{ceremony: $c, credential: {}}')"
problem 400 invalid_request /credential
req DELETE "$P/pk-000000000000000000000000" "${A[@]}" "${SO[@]}"
problem 428 precondition_required
req DELETE "$P/pk-000000000000000000000000" "${A[@]}" "${SO[@]}" -H 'If-Match: *'
problem 404 not_found
req DELETE "$P/pk-000000000000000000000000?bogus=1" "${A[@]}" "${SO[@]}" -H 'If-Match: *'
problem 400 invalid_request
echo "ok: the registration's options; a create's 400s at their pointers and its 413; a delete's 428, 404 and 400"

# 2. The registration window: a sign-in made 601 s ago may not add a passkey.
python3 -I -c 'import sqlite3, sys
c = sqlite3.connect(sys.argv[1]); c.execute("UPDATE login_sessions SET created_at = created_at - 601"); c.commit()' \
  "$STATE/salsa.db"
req POST "$P/registrations" "${A[@]}" "${SO[@]}"
problem 403 forbidden
req POST "$P" "${A[@]}" "${SO[@]}" "${JSONH[@]}" --data-binary "$(jq -cn --arg c "$CEREMONY" '{ceremony: $c, credential: {}}')"
problem 403 forbidden
echo "ok: a sign-in older than 600 s may not add a passkey"

# 3. A DPoP token: the operations take the session alone.
principal pk-bot ops
hdrs h-list "$W/pk-bot.json" GET "$URL$P"
call list GET "$URL$P" "$H"
[[ $HTTP_STATUS == 401 ]] || fail "GET $P with a DPoP token answered $HTTP_STATUS, want 401: $(head -c 300 "$W/list.body")"
if grep -qF "$CEREMONY" "$STATE/stderr"; then fail "the log holds a ceremony id"; fi
salsa_stop || fail "login mode didn't stop cleanly"
echo "ok: a DPoP token gets 401; no ceremony id in the log"

# 4. --dev's browser isn't a person who signs in.
dev_mode
for m in "GET $P" "POST $P/registrations" "DELETE $P/pk-000000000000000000000000"; do
  read -r method path <<<"$m"
  req "$method" "$path" "${SO[@]}" -H 'If-Match: *'
  problem 403 forbidden
done
echo "ok: --dev's browser gets 403 from the passkey operations"
