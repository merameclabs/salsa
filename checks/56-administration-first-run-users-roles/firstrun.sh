#!/usr/bin/env bash
# Gate 56: login mode without an identity provider, and first run, black-box, with curl as a
# browser sends its requests. A ceremony isn't completed here: that needs an authenticator, which
# the e2e suite's Chromium has.
# - Login mode starts with no --config, and with a config without [oidc]. While it has no admin, it
#   writes one first-run line on stderr, before stdout's listening line, with a code of 20 symbols
#   in the link's fragment; /auth/methods says {"oidc": false, "first_run": true}; the OIDC routes
#   send the browser to sign-in with login_unavailable.
# - /auth/setup/start: cross-site 403, 413, 400, a wrong code 403, the email's and the name's 400
#   (their messages start with the member), and for the right code (lowercased, without hyphens)
#   a passkey registration's options for the email. /auth/setup/finish with a credential that
#   doesn't verify: 401, and its ceremony is gone.
# - The code is in no other line of the log, and not in salsa.db.
# - `salsa user grant … admin` closes first run while the server runs (first_run false, start
#   404), and a restart writes no line.
# - [admin] roles = ["boss"]: a grant of `admin` leaves it open, and a grant of `boss` closes it.
# - With Dex in [oidc] and no grant: {"oidc": true, "first_run": true}, and the OIDC start goes to
#   the IdP.
# shellcheck disable=SC2034  # SALSA_STATE and SALSA_PID are read by the sourced helpers (gates 00 and 10)
set -euo pipefail
source "$REPO_ROOT/checks/10-identity/lib.sh"
trap login_cleanup EXIT
SO=(-H 'Sec-Fetch-Site: same-origin')
JSONH=(-H 'Content-Type: application/json')
SYM='[0-9A-HJKMNP-TV-Z]'

plain_start() { # [SERVE ARGS...]: login mode on $PORT and $STATE, with no --config unless given
  mkdir -p "$STATE"
  SALSA_STATE=$STATE
  : >"$STATE/stdout"
  : >"$STATE/stderr"
  salsa_exec "127.0.0.1:$PORT" # on the sockets held_port holds for PORT
  "${SALSA_EXEC[@]}" "$SALSA_BIN" serve --listen "127.0.0.1:$PORT" --public-url "$PUBLIC" --state-dir "$STATE" \
    --web-root "$REPO_ROOT/web/dist" "$@" >"$STATE/stdout" 2>"$STATE/stderr" &
  SALSA_PID=$!
  _await_startup "login mode without [oidc]"
}
first_run_lines() { grep -c '^salsa serve: first run: ' "$STATE/stderr" || true; }
methods() { # WANT (compact JSON)
  req GET /auth/methods -H 'Sec-Fetch-Site: same-origin'
  [[ $HTTP_STATUS == 200 ]] || fail "GET /auth/methods answered $HTTP_STATUS: $(head -c 300 "$RESP")"
  [[ $(jq -cS . "$RESP") == "$(jq -cS . <<<"$1")" ]] || fail "GET /auth/methods is $(cat "$RESP"), want $1"
  [[ $(header cache-control) == *no-store* ]] || fail "GET /auth/methods: Cache-Control '$(header cache-control)'"
}
setup() { # BODY [CURL ARGS...]: POST /auth/setup/start, same-origin
  local body=$1
  shift
  req POST /auth/setup/start "${SO[@]}" "${JSONH[@]}" --data-binary "$body" "$@"
}
want_env() { # STATUS CODE [MESSAGE PREFIX]
  [[ $HTTP_STATUS == "$1" ]] || fail "$LAST answered $HTTP_STATUS, want $1: $(head -c 300 "$RESP")"
  envelope "$2"
  if [[ -n ${3:-} ]]; then
    jq -e --arg p "$3" '.error.message | startswith($p)' "$RESP" >/dev/null ||
      fail "$LAST: the message doesn't start with '$3': $(jq -r .error.message "$RESP")"
  fi
}
body() { # CODE EMAIL NAME
  jq -cn --arg c "$1" --arg e "$2" --arg n "$3" '{code: $c, email: $e, name: $n}'
}

# 1. No --config: passkeys alone, and first run open.
PORT=$(held_port)
PUBLIC=https://localhost:$PORT
STATE=$W/plain
plain_start
[[ $(first_run_lines) == 1 ]] || fail "salsa serve wrote $(first_run_lines) first-run lines before listening, want 1: $(tail -n 20 "$STATE/stderr")"
line=$(grep '^salsa serve: first run: ' "$STATE/stderr")
re="^salsa serve: first run: open $PUBLIC/app/setup#code=($SYM{4}(-$SYM{4}){4}) to make the first admin\$"
[[ $line =~ $re ]] || fail "the first-run line is '$line'"
CODE=${BASH_REMATCH[1]}
PLAIN=${CODE//-/}
methods '{"oidc": false, "first_run": true}'
req GET '/auth/oidc/start?return_to=/app/' "${SO[@]}"
[[ $HTTP_STATUS == 303 && $(header location) == /app/sign-in\?* && $(header location) == *login_error=login_unavailable* ]] ||
  fail "GET /auth/oidc/start without [oidc] answered $HTTP_STATUS to '$(header location)'"
req GET '/auth/oidc/callback?code=x&state=y' -H 'Sec-Fetch-Site: cross-site'
[[ $HTTP_STATUS == 303 && $(header location) == /app/sign-in\?login_error=login_unavailable* ]] ||
  fail "GET /auth/oidc/callback without [oidc] answered $HTTP_STATUS to '$(header location)'"
echo "ok: login mode starts with no --config; one first-run line with a code; methods; login_unavailable"

# 2. /auth/setup/start's steps, in order.
req POST /auth/setup/start "${JSONH[@]}" --data-binary "$(body "$CODE" root@example.test Root)"
want_env 403 forbidden
setup "$(jq -cn --arg p "$(head -c 5000 /dev/zero | tr '\0' a)" '{pad: $p}')"
want_env 413 invalid_request
setup '{}'
want_env 400 invalid_request
setup '{"code": 1, "email": "root@example.test", "name": "Root"}'
want_env 400 invalid_request
setup "$(body AAAA-AAAA-AAAA-AAAA-AAAA root@example.test Root)"
want_env 403 forbidden
setup "$(body "${PLAIN,,}" nobody Root)"
want_env 400 invalid_request 'email: '
setup "$(body "$CODE" root@example.test '')"
want_env 400 invalid_request 'name: '
setup "$(body "${PLAIN,,}" root@example.test Root)"
[[ $HTTP_STATUS == 200 ]] || fail "POST /auth/setup/start with the right code answered $HTTP_STATUS: $(head -c 300 "$RESP")"
jq -e '(keys == ["ceremony", "publicKey"]) and (.ceremony | test("^[A-Za-z0-9_-]{43}$"))
    and .publicKey.rp == {"name": "Salsa", "id": "localhost"}
    and .publicKey.user.name == "root@example.test" and .publicKey.user.displayName == "Root"
    and .publicKey.authenticatorSelection.residentKey == "required"
    and .publicKey.authenticatorSelection.userVerification == "required"
    and ((.publicKey.excludeCredentials // []) == [])' "$RESP" >/dev/null ||
  fail "the first-run registration's options: $(head -c 600 "$RESP")"
CEREMONY=$(jq -r .ceremony "$RESP")
for i in 1 2; do
  req POST /auth/setup/finish "${SO[@]}" "${JSONH[@]}" \
    --data-binary "$(jq -cn --arg c "$CEREMONY" '{ceremony: $c, credential: {}}')"
  want_env 401 unauthenticated
  [[ -z $(header set-cookie) ]] || fail "a failed first-run finish ($i) set a cookie"
done
echo "ok: /auth/setup/start's steps and options; a finish that doesn't verify is 401, its ceremony taken"

# 3. The code is in no other line, and not in the store.
# Each grep may find nothing (the plain form never should): under pipefail its status is kept out.
n=$( (grep -oF "$CODE" "$STATE/stderr" || true; grep -oF "$PLAIN" "$STATE/stderr" || true) | wc -l)
((n == 1)) || fail "the code is in $n places of salsa serve's stderr, want only the first-run line"
if grep -qaF -e "$PLAIN" -e "$CODE" -e "$CEREMONY" "$STATE"/salsa.db*; then
  fail "salsa.db holds the first-run code or its ceremony"
fi
echo "ok: the code is only on the first-run line"

# 4. An admin from the CLI closes first run, while the server runs and after a restart.
tcli grant-root user grant root@example.test admin
want_rc grant-root 0
methods '{"oidc": false, "first_run": false}'
setup "$(body "$CODE" root@example.test Root)"
want_env 404 not_found
salsa_stop || fail "salsa serve didn't stop cleanly"
plain_start
[[ $(first_run_lines) == 0 ]] || fail "a server with an admin wrote a first-run line: $(grep 'first run' "$STATE/stderr")"
methods '{"oidc": false, "first_run": false}'
salsa_stop || fail "salsa serve didn't stop cleanly"
echo "ok: a grant of the admin role closes first run, and a restart writes no line"

# 5. [admin] roles = ["boss"], in a config without [oidc]: only a grant of boss closes it.
STATE=$W/boss
mkdir -p "$STATE"
printf '[admin]\nroles = ["boss"]\n' >"$W/boss.toml"
tcli grant-admin user grant root@example.test admin
want_rc grant-admin 0
plain_start --config "$W/boss.toml"
[[ $(first_run_lines) == 1 ]] || fail "[admin] roles = [\"boss\"] with only admin granted wrote $(first_run_lines) first-run lines"
methods '{"oidc": false, "first_run": true}'
tcli grant-boss user grant boss@example.test boss
want_rc grant-boss 0
methods '{"oidc": false, "first_run": false}'
salsa_stop || fail "salsa serve didn't stop cleanly"
echo "ok: the config's [admin] roles decide who closes first run"

# 6. With an identity provider and no grant: both, and the OIDC start goes to the IdP.
STATE=$W/oidc
PORT=$(held_port)
PUBLIC=https://localhost:$PORT
idp_start
login_config "$W/oidc.toml"
login_start "$W/oidc.toml"
[[ $(first_run_lines) == 1 ]] || fail "a server with [oidc] and no admin wrote $(first_run_lines) first-run lines"
methods '{"oidc": true, "first_run": true}'
start_flow "$W/none.jar"
echo "ok: with [oidc] and no admin, first run is open and the IdP signs people in"
