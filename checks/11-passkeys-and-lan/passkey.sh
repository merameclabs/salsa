#!/usr/bin/env bash
# Gate 11: the passkey HTTP surface, black-box with curl. No authenticator takes part: the e2e suite
# registers and signs in with Chromium's virtual authenticator.
# - The route table has the two sign-in routes, public; dev mode has none of them (404). A
#   person's own passkeys are the contract's passkey_list, passkey_registration_start,
#   passkey_create and passkey_delete (/api/v1/me/passkeys): the old page's /api/passkeys routes
#   are in neither table and answer 404.
# - Without a session, the four operations answer 401 (the contract's problem details).
# - Every passkey POST and the DELETE refuse Sec-Fetch-Site cross-site, same-site, none and a
#   missing header (403), and passkey_list takes only same-origin and none.
# - Sign-in options: a 43-character ceremony, rpId localhost, an empty allowCredentials, user
#   verification required, no mediation, fresh per start. Finishing an unknown ceremony, or a
#   real one with a credential that doesn't verify, is 401 with no cookie; a body that isn't JSON
#   or lacks its fields is 400, and one over 64 KiB is 413.
# - Registration options: rp, user (alice's email, a 16-byte handle that stays the same and
#   differs from bob's), a discoverable credential with user verification, no attestation, ES256
#   and RS256. Bob can't finish alice's ceremony.
# - The list is empty, removing an unknown passkey is 404, and a removal without If-Match 428 or
#   with a query 400.
# - A session over 10 minutes old can't register (403), and still lists and reads the contract's me.
# - At RUST_LOG=debug, no log line and nothing in the store holds a ceremony id.
set -euo pipefail
source "$REPO_ROOT/checks/11-passkeys-and-lan/lib.sh"
trap login_cleanup EXIT
export RUST_LOG=debug

# The route table.
"$SALSA_BIN" routes --json >"$W/routes.json" || fail "salsa routes --json failed"
for r in "POST /auth/passkey/start public" "POST /auth/passkey/finish public"; do
  read -r m p a <<<"$r"
  jq -e --arg m "$m" --arg p "$p" --arg a "$a" 'any(.routes[]; .method == $m and .path == $p and .access == $a)' \
    "$W/routes.json" >/dev/null || fail "login mode's route table has no $m $p ($a)"
done
if jq -e 'any(.routes[]; .path | startswith("/api/passkeys"))' "$W/routes.json" >/dev/null; then
  fail "login mode's route table still has the old page's /api/passkeys routes"
fi
"$SALSA_BIN" routes --dev --json >"$W/dev-routes.json" || fail "salsa routes --dev --json failed"
if jq -e 'any(.routes[]; .path | test("passkey"))' "$W/dev-routes.json" >/dev/null; then
  fail "dev mode's route table has passkey routes"
fi

login_env
SO=(-H 'Sec-Fetch-Site: same-origin')
json() { # METHOD PATH BODY [CURL ARGS...]: a JSON request
  local m=$1 p=$2 b=$3
  shift 3
  req "$m" "$p" -H 'Content-Type: application/json' --data-binary "$b" "$@"
}
want() { # STATUS [CODE]: the last response's status, and its envelope's code
  [[ $HTTP_STATUS == "$1" ]] || fail "$LAST answered $HTTP_STATUS, want $1: $(head -c 300 "$RESP")"
  if [[ -n ${2:-} ]]; then envelope "$2"; fi
}
want_problem() { # STATUS CODE: the last response's status, and the contract's problem's code
  [[ $HTTP_STATUS == "$1" ]] || fail "$LAST answered $HTTP_STATUS, want $1: $(head -c 300 "$RESP")"
  problem "$2"
}
MINE=/api/v1/me/passkeys            # passkey_list (GET), passkey_create (POST)
START=/api/v1/me/passkeys/registrations # passkey_registration_start
NOSUCH=$MINE/pk-000000000000000000000000 # passkey_delete of a passkey no one has
B64='^[A-Za-z0-9_-]{43}$'
# Credentials shaped as a browser's toJSON() makes them, which verify against nothing.
SIGNED='{"id":"AAAA","rawId":"AAAA","type":"public-key","response":{"clientDataJSON":"AAAA","authenticatorData":"AAAA","signature":"AAAA","userHandle":"AAAA"},"clientExtensionResults":{}}'
CREATED='{"id":"AAAA","rawId":"AAAA","type":"public-key","response":{"clientDataJSON":"AAAA","attestationObject":"AAAA"},"clientExtensionResults":{}}'

# Without a session.
for p in "$START" "$MINE"; do
  json POST "$p" '{}' "${SO[@]}"
  want_problem 401 unauthenticated
done
req DELETE "$NOSUCH" -H 'If-Match: *' "${SO[@]}"
want_problem 401 unauthenticated
req GET "$MINE" "${SO[@]}"
want_problem 401 unauthenticated
# The old page's routes are gone.
for p in /api/passkeys/register/start /api/passkeys/register/finish /api/passkeys/remove; do
  json POST "$p" '{}' "${SO[@]}"
  want 404
done
req GET /api/passkeys "${SO[@]}"
want 404

A=$W/alice.jar
B=$W/bob.jar
sign_in "$A" alice@example.test
sign_in "$B" bob@example.test

# Sec-Fetch-Site, with alice's session.
for v in cross-site same-site none missing; do
  args=(-b "$A")
  [[ $v != missing ]] && args+=(-H "Sec-Fetch-Site: $v")
  for p in /auth/passkey/start /auth/passkey/finish; do
    json POST "$p" '{}' "${args[@]}"
    want 403 forbidden
  done
  for p in "$START" "$MINE"; do
    json POST "$p" '{}' "${args[@]}"
    want_problem 403 forbidden
  done
  req DELETE "$NOSUCH" -H 'If-Match: *' "${args[@]}"
  want_problem 403 forbidden
done
for v in cross-site same-site missing; do
  args=(-b "$A")
  [[ $v != missing ]] && args+=(-H "Sec-Fetch-Site: $v")
  req GET "$MINE" "${args[@]}"
  want_problem 403 forbidden
done
req GET "$MINE" -b "$A" -H 'Sec-Fetch-Site: none'
want 200

# Sign-in options.
json POST /auth/passkey/start '' "${SO[@]}"
want 200
[[ $(header cache-control) == *no-store* ]] || fail "POST /auth/passkey/start: Cache-Control is '$(header cache-control)'"
jq -e --arg b "$B64" '(keys == ["ceremony", "publicKey"]) and (.ceremony | test($b))
    and .publicKey.rpId == "localhost" and .publicKey.allowCredentials == []
    and .publicKey.userVerification == "required" and (.publicKey.challenge | test($b))
    and (.publicKey | has("mediation") | not)' "$RESP" >/dev/null ||
  fail "the sign-in options aren't as expected: $(head -c 600 "$RESP")"
C1=$(jq -r .ceremony "$RESP")
CH1=$(jq -r .publicKey.challenge "$RESP")
json POST /auth/passkey/start '' "${SO[@]}"
want 200
C2=$(jq -r .ceremony "$RESP")
CH2=$(jq -r .publicKey.challenge "$RESP")
[[ $C1 != "$C2" && $CH1 != "$CH2" ]] || fail "two sign-in starts gave the same ceremony or challenge"

# Finishing a sign-in.
json POST /auth/passkey/finish "{\"ceremony\":\"$(printf 'x%.0s' {1..43})\",\"credential\":$SIGNED}" "${SO[@]}"
want 401 unauthenticated
json POST /auth/passkey/finish "{\"ceremony\":\"$C1\",\"credential\":$SIGNED}" "${SO[@]}"
want 401 unauthenticated
[[ -z $(header set-cookie) ]] || fail "a failed passkey sign-in set a cookie: $(header set-cookie)"
json POST /auth/passkey/finish 'not json' "${SO[@]}"
want 400 invalid_request
json POST /auth/passkey/finish '{}' "${SO[@]}"
want 400 invalid_request
json POST /auth/passkey/finish "{\"ceremony\":\"$C2\"}" "${SO[@]}"
want 400 invalid_request
big=$(head -c 70000 /dev/zero | tr '\0' a)
json POST /auth/passkey/finish "{\"ceremony\":\"$C2\",\"credential\":{\"pad\":\"$big\"}}" "${SO[@]}"
want 413 invalid_request

# Registration options.
json POST "$START" '' -b "$A" "${SO[@]}"
want 200
jq -e --arg b "$B64" '(keys == ["ceremony", "publicKey"]) and (.ceremony | test($b))
    and .publicKey.rp == {"name": "Salsa", "id": "localhost"}
    and .publicKey.user.name == "alice@example.test" and (.publicKey.user.id | test("^[A-Za-z0-9_-]{22}$"))
    and .publicKey.authenticatorSelection.residentKey == "required"
    and .publicKey.authenticatorSelection.requireResidentKey == true
    and .publicKey.authenticatorSelection.userVerification == "required"
    and .publicKey.attestation == "none" and (.publicKey.challenge | test($b))
    and ([.publicKey.pubKeyCredParams[].alg] | contains([-7, -257]))' "$RESP" >/dev/null ||
  fail "the registration options aren't as expected: $(head -c 800 "$RESP")"
AC=$(jq -r .ceremony "$RESP")
AU=$(jq -r .publicKey.user.id "$RESP")
json POST "$START" '' -b "$A" "${SO[@]}"
want 200
[[ $(jq -r .publicKey.user.id "$RESP") == "$AU" ]] || fail "alice's user handle changed between two starts"
AC2=$(jq -r .ceremony "$RESP")
json POST "$START" '' -b "$B" "${SO[@]}"
want 200
BU=$(jq -r .publicKey.user.id "$RESP")
[[ $BU != "$AU" ]] || fail "alice and bob have the same user handle"

# Finishing a registration (passkey_create): another user's ceremony, and bodies.
json POST "$MINE" "{\"ceremony\":\"$AC\",\"credential\":$CREATED}" -b "$B" "${SO[@]}"
want_problem 400 invalid_request
json POST "$MINE" "{\"ceremony\":\"$AC2\",\"credential\":$CREATED}" -b "$A" "${SO[@]}"
want_problem 400 invalid_request
json POST "$MINE" 'not json' -b "$A" "${SO[@]}"
want_problem 400 invalid_request

# Listing and removing.
req GET "$MINE" -b "$A" "${SO[@]}"
want 200
jq -e '. == {"items": [], "next_cursor": null}' "$RESP" >/dev/null || fail "alice's passkey list: $(head -c 300 "$RESP")"
req DELETE "$NOSUCH" -H 'If-Match: *' -b "$A" "${SO[@]}"
want_problem 404 not_found
req DELETE "$NOSUCH" -b "$A" "${SO[@]}"
want_problem 428 precondition_required
req DELETE "$NOSUCH?id=pk-000000000000000000000000" -H 'If-Match: *' -b "$A" "${SO[@]}"
want_problem 400 invalid_request

# The registration window: alice's session, made over 10 minutes ago.
python3 -I - "$STATE/salsa.db" "$(cookie "$A" __Host-salsa_session)" <<'PY'
import hashlib
import sqlite3
import sys

c = sqlite3.connect(sys.argv[1], timeout=5)
n = c.execute(
    "UPDATE login_sessions SET created_at = created_at - 601 WHERE token_sha256 = ?",
    (hashlib.sha256(sys.argv[2].encode()).digest(),),
).rowcount
c.commit()
sys.exit(0 if n == 1 else f"FAIL: {n} login sessions matched alice's cookie")
PY
json POST "$START" '' -b "$A" "${SO[@]}"
want_problem 403 forbidden
json POST "$MINE" "{\"ceremony\":\"$AC\",\"credential\":$CREATED}" -b "$A" "${SO[@]}"
want_problem 403 forbidden
req GET "$MINE" -b "$A" "${SO[@]}"
want 200
req GET /api/v1/me -b "$A" "${SO[@]}"
want 200
jq -e '.method == "oidc"' "$RESP" >/dev/null || fail "alice's me: $(head -c 300 "$RESP")"

# No ceremony id in the log or the store.
for c in "$C1" "$C2" "$AC" "$AC2"; do
  if grep -qF -- "$c" "$LOG_FILE"; then fail "a log line holds a ceremony id"; fi
  for f in "$STATE"/salsa.db*; do
    if grep -qaF -- "$c" "$f"; then fail "$f holds a ceremony id"; fi
  done
done
salsa_stop || fail "login mode didn't stop cleanly"

# Dev mode has none of the routes, and its browser, no person, has no passkeys.
salsa_start
BASE=$SALSA_URL
json POST /auth/passkey/start ''
want 404
req GET /api/passkeys
want 404
req GET "$MINE" "${SO[@]}"
want_problem 403 forbidden
echo ok
