#!/usr/bin/env bash
# Gate 10: response headers and cookie attributes.
# - The exact CSP (Trusted Types included), nosniff, no-referrer, COOP and COEP on pages, assets,
#   API and auth responses, in both modes. Cache-Control: no-store on /api/* and /auth/*.
# - The login cookie at the start, the session cookie at the callback, both cleared where they
#   should be, with exact attributes and never a Domain.
set -euo pipefail
source "$REPO_ROOT/checks/10-identity/lib.sh"
trap login_cleanup EXIT

CSP="default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' data: blob:; connect-src 'self'; worker-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'; require-trusted-types-for 'script'; trusted-types salsa"
# The page is the app's: its page at /app/, its assets under /app/assets/.
asset=$(cd "$REPO_ROOT/web/dist" && find app/assets -name '*.js' | head -n 1)
[[ -n $asset ]] || fail "web/dist has no JavaScript asset (gate 00's web.build check builds it)"

security_headers() { # WHAT
  [[ $(header content-security-policy) == "$CSP" ]] || fail "$1: CSP is '$(header content-security-policy)'"
  [[ $(header x-content-type-options) == nosniff ]] || fail "$1: X-Content-Type-Options"
  [[ $(header referrer-policy) == no-referrer ]] || fail "$1: Referrer-Policy"
  [[ $(header cross-origin-opener-policy) == same-origin ]] || fail "$1: COOP"
  [[ $(header cross-origin-embedder-policy) == require-corp ]] || fail "$1: COEP"
}
no_store() { # WHAT
  [[ $(header cache-control) == *no-store* ]] || fail "$1: Cache-Control is '$(header cache-control)', want no-store"
}

# set_cookie NAME VALUE-REGEX SAMESITE MAX-AGE: the last response sets NAME with exactly these
# attributes (in any order, names case-insensitive): Path=/, Secure, HttpOnly, SameSite, Max-Age.
set_cookie() {
  python3 -I - "$HDRS" "$@" <<'PY' || fail "$LAST: Set-Cookie for $1 isn't as expected: $(grep -i '^set-cookie' "$HDRS" | tr -d '\r')"
import re
import sys

path, name, value_re, same_site, max_age = sys.argv[1:]
lines = [l.split(":", 1)[1].strip() for l in open(path, errors="replace") if l.lower().startswith("set-cookie:")]
mine = [l for l in lines if l.split("=", 1)[0] == name]
if len(mine) != 1:
    sys.exit(1)
parts = [p.strip() for p in mine[0].split(";")]
value = parts[0].split("=", 1)[1]
attrs = {}
for p in parts[1:]:
    k, _, v = p.partition("=")
    attrs[k.strip().lower()] = v.strip()
want = {"path": "/", "secure": "", "httponly": "", "samesite": same_site.lower(), "max-age": max_age}
got = {k: (v.lower() if k == "samesite" else v) for k, v in attrs.items()}
ok = re.fullmatch(value_re, value) is not None and got == want
sys.exit(0 if ok else 1)
PY
}

login_env
same=(-H 'Sec-Fetch-Site: same-origin')
req GET / -H 'Sec-Fetch-Site: cross-site'
[[ $HTTP_STATUS == 303 && $(header location) == /app/ ]] ||
  fail "GET / (cross-site, as after the IdP's redirect) answered $HTTP_STATUS to '$(header location)', want 303 to /app/"
security_headers "login mode GET /"
req GET /app/ -H 'Sec-Fetch-Site: cross-site'
[[ $HTTP_STATUS == 200 ]] || fail "GET /app/ (cross-site, as after the IdP's redirect) answered $HTTP_STATUS"
security_headers "login mode GET /app/"
req GET "/$asset"
[[ $HTTP_STATUS == 200 ]] || fail "GET /$asset answered $HTTP_STATUS"
security_headers "login mode GET /$asset"
req GET /api/v1/me "${same[@]}"
[[ $HTTP_STATUS == 401 ]] || fail "login mode GET /api/v1/me without a session answered $HTTP_STATUS, want 401"
security_headers "login mode GET /api/v1/me (401)"
no_store "GET /api/v1/me"
req GET /api/v1/targets "${same[@]}"
no_store "GET /api/v1/targets"
req GET /healthz
security_headers "login mode GET /healthz"

# The login cookie, set by the start.
J=$W/alice.jar
start_flow "$J"
security_headers "GET /auth/oidc/start"
no_store "GET /auth/oidc/start"
set_cookie __Host-salsa_login '[A-Za-z0-9_-]{43}' Lax 600

# The session cookie, set by the callback, which clears the login cookie.
idp_login "$J" "$SIGNIN_AUTHZ" alice@example.test
callback "$J" "$SIGNIN_CALLBACK"
[[ $HTTP_STATUS == 303 ]] || fail "the callback answered $HTTP_STATUS"
no_store "the callback"
set_cookie __Host-salsa_session '[A-Za-z0-9_-]{43}' Strict 43200
set_cookie __Host-salsa_login '' Lax 0

# A failed callback clears the login cookie.
start_flow "$W/other.jar"
callback "$W/other.jar" "$PUBLIC/auth/oidc/callback?code=x&state=y"
[[ $(header location) == "/?login_error=login_expired" ]] || fail "a callback with a wrong state: '$(header location)'"
set_cookie __Host-salsa_login '' Lax 0

# Signing out clears the session cookie.
req POST /auth/logout -b "$J" "${same[@]}" -d ''
[[ $HTTP_STATUS == 204 ]] || fail "POST /auth/logout answered $HTTP_STATUS"
no_store "POST /auth/logout"
set_cookie __Host-salsa_session '' Strict 0
if grep -qi '^set-cookie:.*domain=' "$HDRS"; then fail "a cookie has a Domain attribute"; fi
salsa_stop || fail "login mode didn't stop cleanly"

# Dev mode: the same headers, and the dev user's `me`.
salsa_start
# shellcheck disable=SC2034  # req reads BASE
BASE=$SALSA_URL
req GET /
security_headers "dev mode GET /"
req GET /app/
[[ $HTTP_STATUS == 200 ]] || fail "dev mode GET /app/ answered $HTTP_STATUS"
security_headers "dev mode GET /app/"
req GET /api/v1/targets
security_headers "dev mode GET /api/v1/targets"
no_store "dev mode GET /api/v1/targets"
req GET /api/v1/me
[[ $HTTP_STATUS == 200 ]] || fail "dev mode GET /api/v1/me answered $HTTP_STATUS"
no_store "dev mode GET /api/v1/me"
jq -e '. == {id: "dev", kind: "dev", name: "dev", email: null, roles: [], method: "dev", expires_at: null,
  admin: true, auditor: true, sysadmin: false}' "$RESP" >/dev/null ||
  fail "dev mode's me: $(cat "$RESP")"
echo ok
