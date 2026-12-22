#!/usr/bin/env bash
# shellcheck disable=SC2034  # the captured values are read indirectly, as ${!v}
# Gate 10: no secret of the sign-in reaches a log or the store. At RUST_LOG=debug, across a sign-in,
# a terminal session and a sign-out, salsa serve's log (every process of its tree writes to it) and
# salsa.db with its WAL hold none of: the client secret, the authorization code, the state, the
# nonce, the login cookie, the session cookie, or JWT text.
set -euo pipefail
source "$REPO_ROOT/checks/10-identity/lib.sh"
trap login_cleanup EXIT
export RUST_LOG=debug
login_env

J=$W/alice.jar
start_flow "$J"
state=$(query_param "$SIGNIN_AUTHZ" state)
nonce=$(query_param "$SIGNIN_AUTHZ" nonce)
login_cookie=$(cookie "$J" __Host-salsa_login)
idp_login "$J" "$SIGNIN_AUTHZ" alice@example.test
code=$(query_param "$SIGNIN_CALLBACK" code)
callback "$J" "$SIGNIN_CALLBACK"
[[ $HTTP_STATUS == 303 && $SIGNIN_DONE == / ]] || fail "the sign-in failed: $HTTP_STATUS '$SIGNIN_DONE'"
session_cookie=$(cookie "$J" __Host-salsa_session)
probe "$J" --target dev-ssh --cmd 'echo hygiene-ok' --dump-diffs "$W/diffs" >/dev/null || fail "the session failed"
req POST /auth/logout -b "$J" -H 'Sec-Fetch-Site: same-origin' -d ''
[[ $HTTP_STATUS == 204 ]] || fail "POST /auth/logout answered $HTTP_STATUS"
salsa_stop || fail "salsa serve didn't stop cleanly"

secret=$(head -n 1 "$IDP_SECRET_FILE")
for v in secret code state nonce login_cookie session_cookie; do
  val=${!v}
  [[ ${#val} -ge 16 ]] || fail "the check couldn't capture the $v (${#val} characters)"
done
grep -q 'DEBUG' "$LOG_FILE" || fail "the log has no DEBUG lines: RUST_LOG=debug didn't reach salsa serve"
for what in 'signed in' 'signed out' 'dialed'; do
  grep -q "$what" "$LOG_FILE" || fail "the log has no '$what' line"
done
for f in "$LOG_FILE" "$STATE"/salsa.db*; do
  for v in secret code state nonce login_cookie session_cookie; do
    if grep -qaF -- "${!v}" "$f"; then fail "$(basename "$f") holds the $v"; fi
  done
  if grep -qaE 'eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}' "$f"; then fail "$(basename "$f") holds JWT text"; fi
done
echo ok
