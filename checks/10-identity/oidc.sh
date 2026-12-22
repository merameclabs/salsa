#!/usr/bin/env bash
# Gate 10: OIDC sign-in end to end, through Dex, with curl as the browser.
# - The authorization request: code flow, S256, fresh state and nonce, the exact redirect URI.
# - The callback signs alice in: the contract's me, the user in the store, the token hashed at rest.
# - Refused: a replayed callback, a changed state, the callback in another cookie jar, a code from
#   another flow, an IdP error and a foreign iss.
# - A second sign-in and signing out revoke the token on the server.
# - With the IdP down, a fresh server's start redirects with login_failed.
set -euo pipefail
source "$REPO_ROOT/checks/10-identity/lib.sh"
trap login_cleanup EXIT
login_env

same=(-H 'Sec-Fetch-Site: same-origin')
b64url='^[A-Za-z0-9_-]{43}$'

# The authorization request.
J=$W/alice.jar
start_flow "$J"
authz=$SIGNIN_AUTHZ
[[ $(query_param "$authz" response_type) == code ]] || fail "response_type isn't code: $authz"
[[ $(query_param "$authz" client_id) == "$IDP_CLIENT" ]] || fail "client_id: $authz"
[[ $(query_param "$authz" redirect_uri) == "$PUBLIC/auth/oidc/callback" ]] || fail "redirect_uri: $authz"
for s in openid email profile; do
  [[ " $(query_param "$authz" scope) " == *" $s "* ]] || fail "scope lacks $s: $authz"
done
[[ $(query_param "$authz" code_challenge_method) == S256 ]] || fail "code_challenge_method isn't S256: $authz"
for p in state nonce code_challenge; do
  [[ $(query_param "$authz" "$p") =~ $b64url ]] || fail "$p isn't 43 base64url characters: $authz"
done
[[ $(query_param "$authz" state) != "$(query_param "$authz" nonce)" ]] || fail "state and nonce are equal"
[[ $(cookie "$J" __Host-salsa_login) =~ $b64url ]] || fail "the start set no 43-character __Host-salsa_login"

# Dex, then the callback: a 303 to /, the session cookie, and the login cookie cleared.
idp_login "$J" "$authz" alice@example.test
first_callback=$SIGNIN_CALLBACK
[[ $(query_param "$first_callback" state) == "$(query_param "$authz" state)" ]] || fail "the IdP returned another state"
callback "$J" "$first_callback"
[[ $HTTP_STATUS == 303 && $SIGNIN_DONE == / ]] || fail "the callback answered $HTTP_STATUS to '$SIGNIN_DONE'"
C1=$(cookie "$J" __Host-salsa_session)
[[ $C1 =~ $b64url ]] || fail "no 43-character __Host-salsa_session after the callback"
[[ -z $(cookie "$J" __Host-salsa_login) ]] || fail "the callback didn't clear __Host-salsa_login"

req GET /api/v1/me -b "$J" "${same[@]}"
[[ $HTTP_STATUS == 200 ]] || fail "GET /api/v1/me answered $HTTP_STATUS"
now=$(date +%s) # wall clock: held against the session's expires_at, which is on it
jq -e --argjson now "$now" '(keys == ["admin", "auditor", "email", "expires_at", "id", "kind", "method", "name",
    "roles", "sysadmin"]) and .kind == "user" and .method == "oidc" and .roles == ["ops"] and .email == "alice@example.test"
    and (.id | test("^u-[0-9a-f]{24}$")) and (.name | type == "string")
    and ((.expires_at | fromdateiso8601) - ($now + 43200) | fabs < 300)' "$RESP" >/dev/null ||
  fail "GET /api/v1/me: $(cat "$RESP")"
user_id=$(jq -r .id "$RESP")
log_has '\bsigned in\b' "$user_id" 'alice@example\.test' || fail "no 'signed in' log line for alice"
tcli users user list --json
want_rc users 0
jq -e --arg iss "$IDP_ISSUER" --arg id "$user_id" '.users | length == 1 and (.[0] | .id == $id
    and .issuer == $iss and .email == "alice@example.test" and .email_verified == true and .roles == ["ops"])' \
  "$W/users.out" >/dev/null || fail "user list after sign-in: $(cat "$W/users.out")"

# The store holds the token's SHA-256, never the token.
hash=$(printf '%s' "$C1" | sha256sum | cut -d' ' -f1)
python3 -I - "$STATE/salsa.db" "$hash" <<'PY' || fail "login_sessions doesn't hold the token's SHA-256"
import sqlite3
import sys

c = sqlite3.connect(f"file:{sys.argv[1]}?mode=ro", uri=True)
rows = [r[0].hex() for r in c.execute("SELECT token_sha256 FROM login_sessions")]
sys.exit(0 if sys.argv[2] in rows else 1)
PY
for f in "$STATE"/salsa.db*; do
  if grep -qaF "$C1" "$f"; then fail "$f holds the session cookie's value"; fi
done

# A replayed callback: the flow was used.
callback "$W/alice.jar" "$first_callback"
[[ $HTTP_STATUS == 303 && $SIGNIN_DONE == "/?login_error=login_expired" ]] ||
  fail "a replayed callback answered $HTTP_STATUS to '$SIGNIN_DONE'"
req GET /api/v1/me -b "$J" "${same[@]}"
[[ $HTTP_STATUS == 200 ]] || fail "after a replayed callback, the session answered $HTTP_STATUS"

# A changed state, and then the flow is gone for its real callback too.
J2=$W/j2.jar
start_flow "$J2"
idp_login "$J2" "$SIGNIN_AUTHZ" alice@example.test
real=$SIGNIN_CALLBACK
state=$(query_param "$real" state)
callback "$J2" "${real/state=$state/state=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA}"
[[ $SIGNIN_DONE == "/?login_error=login_expired" ]] || fail "a changed state: '$SIGNIN_DONE'"
callback "$J2" "$real"
[[ $SIGNIN_DONE == "/?login_error=login_expired" ]] || fail "the real callback after a changed state: '$SIGNIN_DONE'"

# The callback in another cookie jar (without the login cookie).
J3=$W/j3.jar
start_flow "$J3"
idp_login "$J3" "$SIGNIN_AUTHZ" alice@example.test
callback "$W/empty.jar" "$SIGNIN_CALLBACK"
[[ $SIGNIN_DONE == "/?login_error=login_expired" ]] || fail "the callback without its login cookie: '$SIGNIN_DONE'"

# A code from another flow: the token request carries this flow's PKCE verifier, so it fails.
J5=$W/j5.jar
J6=$W/j6.jar
start_flow "$J5"
idp_login "$J5" "$SIGNIN_AUTHZ" alice@example.test
cb5=$SIGNIN_CALLBACK
start_flow "$J6"
idp_login "$J6" "$SIGNIN_AUTHZ" alice@example.test
code5=$(query_param "$cb5" code)
code6=$(query_param "$SIGNIN_CALLBACK" code)
callback "$J5" "${cb5/code=$code5/code=$code6}"
[[ $SIGNIN_DONE == "/?login_error=login_failed" ]] || fail "a code from another flow: '$SIGNIN_DONE'"
log_has 'sign-in failed' 'login_failed' || fail "no 'sign-in failed' log line with login_failed"
[[ -z $(cookie "$J5" __Host-salsa_session) ]] || fail "a failed sign-in set a session cookie"

# An IdP error is login_denied; an iss parameter for another issuer is login_failed.
J7=$W/j7.jar
start_flow "$J7"
callback "$J7" "$PUBLIC/auth/oidc/callback?error=access_denied&state=$(query_param "$SIGNIN_AUTHZ" state)"
[[ $SIGNIN_DONE == "/?login_error=login_denied" ]] || fail "an IdP error: '$SIGNIN_DONE'"
J8=$W/j8.jar
start_flow "$J8"
idp_login "$J8" "$SIGNIN_AUTHZ" alice@example.test
callback "$J8" "$SIGNIN_CALLBACK&iss=https%3A%2F%2Fevil.example"
[[ $SIGNIN_DONE == "/?login_error=login_failed" ]] || fail "a foreign iss: '$SIGNIN_DONE'"

# A second sign-in in the same jar gets a new token, and the first one stops working.
sign_in "$J" alice@example.test
C2=$(cookie "$J" __Host-salsa_session)
[[ $C2 =~ $b64url && $C2 != "$C1" ]] || fail "a second sign-in kept the token"
req GET /api/v1/me -H "Cookie: __Host-salsa_session=$C1" "${same[@]}"
[[ $HTTP_STATUS == 401 ]] || fail "the first token still works after a second sign-in ($HTTP_STATUS)"
problem unauthenticated

# Signing out revokes the token on the server, not only in the browser.
req POST /auth/logout -b "$J" -c "$J" "${same[@]}" -d ''
[[ $HTTP_STATUS == 204 ]] || fail "POST /auth/logout answered $HTTP_STATUS"
req GET /api/v1/me -H "Cookie: __Host-salsa_session=$C2" "${same[@]}"
[[ $HTTP_STATUS == 401 ]] || fail "the token still works after signing out ($HTTP_STATUS)"
log_has '\bsigned out\b' "$user_id" || fail "no 'signed out' log line for alice"

# With the IdP down, a fresh server (no cached discovery) starts, and its start says login_failed.
# Stopping the IdP removes its directory, with the client secret and CA files the config names:
# the config keeps copies, so that it still loads.
cp "$IDP_SECRET_FILE" "$W/idp-client-secret"
cp "$IDP_CA" "$W/idp-ca.pem"
IDP_SECRET_FILE=$W/idp-client-secret IDP_CA=$W/idp-ca.pem login_config "$W/salsa.toml"
idp_stop
salsa_stop || fail "login mode didn't stop cleanly"
login_start "$W/salsa.toml"
req GET /auth/oidc/start "${same[@]}"
[[ $HTTP_STATUS == 303 && $(header location) == "/?login_error=login_failed" ]] ||
  fail "with the IdP down, the start answered $HTTP_STATUS to '$(header location)'"
echo ok
