#!/usr/bin/env bash
# Gate 53: the app at /app/ and the sign-in's return_to, black-box.
# - --dev, with --web-root web/dist (gate 32's package.sh checks the built-in files): /app is 308 to
#   /app/; /app/ and every deep link answer web/dist/app/index.html, no-cache, with the CSP exactly
#   gate 10's and the other security headers; every file under web/dist/app/assets answers byte
#   for byte, immutable; the client's assets are one client-HASH/ directory with the six files and
#   their hash; /app/assets/ and what isn't there are 404; the page names only /app/assets/,
#   and the manifest and icons, which answer no-cache.
# - Login mode with the test IdP: a valid return_to sets __Host-salsa_return and a sign-in comes
#   back to it, clearing the cookie; a failed callback lands on /app/sign-in?login_error=CODE; a bad
#   return_to is 400; without one, the sign-in ends at / as before.
set -euo pipefail
source "$REPO_ROOT/checks/10-identity/lib.sh"
trap login_cleanup EXIT
DIST=$REPO_ROOT/web/dist
APPD=$DIST/app
CSP="default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' data: blob:; connect-src 'self'; worker-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'; require-trusted-types-for 'script'; trusted-types salsa"
IMMUTABLE='public, max-age=31536000, immutable'
[[ -f $APPD/index.html ]] || fail "$APPD/index.html is missing (00.web.build builds it)"

secure() { # WHAT: the last response's security headers
  [[ $(header content-security-policy) == "$CSP" ]] || fail "$1: the CSP is '$(header content-security-policy)', not gate 10's"
  [[ $(header x-content-type-options) == nosniff ]] || fail "$1: no X-Content-Type-Options: nosniff"
  [[ $(header referrer-policy) == no-referrer ]] || fail "$1: no Referrer-Policy: no-referrer"
  [[ $(header cross-origin-opener-policy) == same-origin ]] || fail "$1: no COOP same-origin"
  [[ $(header cross-origin-embedder-policy) == require-corp ]] || fail "$1: no COEP require-corp"
}
page() { # PATH: answers the app's page
  req GET "$1" --path-as-is
  [[ $HTTP_STATUS == 200 ]] || fail "GET $1 answered $HTTP_STATUS, want 200 (the app's page)"
  cmp -s "$RESP" "$APPD/index.html" || fail "GET $1 isn't web/dist/app/index.html"
  [[ $(header content-type) == 'text/html; charset=utf-8' ]] || fail "GET $1: Content-Type '$(header content-type)'"
  [[ $(header cache-control) == no-cache ]] || fail "GET $1: Cache-Control '$(header cache-control)', want no-cache"
  secure "GET $1"
}
missing() { # PATH: 404, not the app's page
  req GET "$1" --path-as-is
  [[ $HTTP_STATUS == 404 ]] || fail "GET $1 answered $HTTP_STATUS, want 404"
  ! cmp -s "$RESP" "$APPD/index.html" || fail "GET $1 answered the app's page"
}

# 1. --dev, in a state directory of its own (login mode's is gate 10's $W/state).
STATE=$W/dev-state
sshd_start
write_config "$W/dev.toml" "$SSHD_HOSTKEY"
dev_start "$W/dev.toml"
BASE=$SALSA_URL
req GET /app
[[ $HTTP_STATUS == 308 && $(header location) == /app/ ]] || fail "GET /app answered $HTTP_STATUS to '$(header location)', want 308 to /app/"
for p in /app/ /app/targets/dev-ssh /app/targets/a%20b /app/gallery /app/sign-in?login_error=login_failed /app/no/such/route; do
  page "$p"
done
n=0
while IFS= read -r -d '' f; do
  r=${f#"$DIST"}
  req GET "$r"
  [[ $HTTP_STATUS == 200 ]] || fail "GET $r answered $HTTP_STATUS, want 200"
  cmp -s "$RESP" "$f" || fail "GET $r isn't ${f#"$REPO_ROOT"/} byte for byte"
  [[ $(header cache-control) == "$IMMUTABLE" ]] || fail "GET $r: Cache-Control '$(header cache-control)'"
  secure "GET $r"
  n=$((n + 1))
done < <(find "$APPD/assets" -type f -print0)
((n > 0)) || fail "web/dist/app/assets has no files"
mapfile -t dirs < <(find "$APPD/assets" -mindepth 1 -maxdepth 1 -type d -name 'client-*')
((${#dirs[@]} == 1)) || fail "web/dist/app/assets has ${#dirs[@]} client-HASH directories, not one"
want=$(python3 -I - "${dirs[0]}" <<'PY'
import hashlib, sys
from pathlib import Path
d = Path(sys.argv[1])
names = ["net-worker.js", "display-worker.js", "codec-worker.js", "audio-worklet.js", "ghostty-vt.wasm", "salsa_codecs_bg.wasm"]
present = sorted(p.name for p in d.iterdir())
if present != sorted(names):
    sys.exit(f"{d.name} holds {present}, not {sorted(names)}")
h = hashlib.sha256()
for n in names:
    src = Path(sys.argv[1]).parents[3] / "packages" / "client" / "dist" / n
    if (d / n).read_bytes() != src.read_bytes():
        sys.exit(f"{d.name}/{n} isn't web/packages/client/dist/{n}")
    h.update(n.encode() + b"\0" + (d / n).read_bytes() + b"\0")
print("client-" + h.hexdigest()[:16])
PY
) || fail "the client's assets: $want"
[[ $(basename "${dirs[0]}") == "$want" ]] || fail "the client's assets are in $(basename "${dirs[0]}"), not $want (the hash of the six files)"
grep -qF "/app/assets/$want/" -r "$APPD/assets" --include='*.js' ||
  fail "no script of the app names /app/assets/$want/, the elements' assets base"
for p in /app/assets/ /app/assets/no-such-file.js "/app/assets/client-0000000000000000/net-worker.js" \
  /app/assets/../index.html /app/assets/..%2Findex.html; do
  missing "$p"
done
# The page names only what the server serves: its assets, and the manifest and the icons, which
# answer here.
fixed=$(
  python3 -I - "$APPD/index.html" <<'PY'
import re, sys
html = open(sys.argv[1], encoding="utf-8").read()
urls = re.findall(r'\b(?:src|href)="([^"]*)"', html)
fixed = [u for u in urls if u == "/app/manifest.webmanifest" or re.fullmatch(r"/app/icons/[A-Za-z0-9_-][A-Za-z0-9._-]*", u)]
bad = [u for u in urls if not u.startswith("/app/assets/") and u not in fixed]
if not urls or bad:
    sys.exit(f"its URLs: {urls}")
print(" ".join(fixed))
PY
) || fail "web/dist/app/index.html names something outside /app/assets/, the manifest and the icons"
for p in $fixed; do
  req GET "$p"
  [[ $HTTP_STATUS == 200 ]] || fail "GET $p (which the page names) answered $HTTP_STATUS, want 200"
  [[ $(header cache-control) == no-cache ]] || fail "GET $p: Cache-Control '$(header cache-control)', want no-cache"
  secure "GET $p"
done
salsa_stop || fail "dev mode didn't stop cleanly"
sshd_stop
echo "ok: --dev serves the app's page at /app/ and its deep links, $n assets immutable, and 404s"

# 2. Login mode: return_to.
BASE=""
STATE=$W/state
login_env
ret() { # VALUE: GET /auth/oidc/start?return_to=VALUE (VALUE already encoded), as a same-origin link
  req GET "/auth/oidc/start?return_to=$1" -b "$W/r.jar" -c "$W/r.jar" -H 'Sec-Fetch-Site: same-origin'
}
for bad in '' '%2F%2Fevil.example%2Fapp%2F' 'https%3A%2F%2Fevil.example%2Fapp%2F' '%2Fapp' '%2Fother%2F' \
  '%2Fapp%2F..%2Findex.html' '%2Fapp%2F.%2Fx' '%2Fapp%2Fx%5Cy' '%2Fapp%2Fx%23y' '%2Fapp%2F%2F' '%2Fapp%2Fa%20b' \
  '%2Fapp%2F%252F%252Fevil.example'; do
  ret "$bad"
  [[ $HTTP_STATUS == 400 ]] || fail "return_to='$bad' answered $HTTP_STATUS, want 400"
  [[ $(header content-type) == text/plain* ]] || fail "return_to='$bad': Content-Type '$(header content-type)'"
  grep -qF 'return_to must be a path under /app/' "$RESP" || fail "return_to='$bad' said: $(head -c 200 "$RESP")"
done
target='/app/targets/dev-ssh?x=1'
ret '%2Fapp%2Ftargets%2Fdev-ssh%3Fx%3D1'
[[ $HTTP_STATUS == 303 && $(header location) == "$IDP_ISSUER/"* ]] || fail "a valid return_to answered $HTTP_STATUS to '$(header location)'"
set_cookie=$(grep -i '^set-cookie: __Host-salsa_return=' "$HDRS" | head -n 1 | tr -d '\r') ||
  fail "a valid return_to set no __Host-salsa_return cookie: $(grep -i '^set-cookie' "$HDRS")"
for attr in 'Path=/' 'Secure' 'HttpOnly' 'SameSite=Lax' 'Max-Age=3600'; do
  [[ "; ${set_cookie#*: }; " == *"; $attr;"* ]] || fail "__Host-salsa_return lacks $attr: $set_cookie"
done
value=$(sed -E 's/^[^=]*=([^;]*).*/\1/' <<<"${set_cookie#*: }")
decoded=$(python3 -I -c 'import base64, sys; v = sys.argv[1]; print(base64.urlsafe_b64decode(v + "=" * (-len(v) % 4)).decode())' "$value")
[[ $decoded == "$target" ]] || fail "__Host-salsa_return holds '$decoded', not '$target'"
SIGNIN_AUTHZ=$(header location)
idp_login "$W/r.jar" "$SIGNIN_AUTHZ" alice@example.test
callback "$W/r.jar" "$SIGNIN_CALLBACK"
[[ $HTTP_STATUS == 303 && $SIGNIN_DONE == "$target" ]] || fail "the callback answered $HTTP_STATUS to '$SIGNIN_DONE', want 303 to $target"
grep -qiE '^set-cookie: __Host-salsa_return=;.*Max-Age=0' "$HDRS" || fail "the callback didn't clear __Host-salsa_return: $(grep -i '^set-cookie' "$HDRS")"
[[ -n $(cookie "$W/r.jar" __Host-salsa_session) ]] || fail "the sign-in through return_to made no session"
echo "ok: a sign-in from return_to comes back to $target"

# A failed callback (its state changed) lands on the app's sign-in with the code.
ret '%2Fapp%2F'
idp_login "$W/r.jar" "$(header location)" alice@example.test
bad_cb=$(python3 -I -c 'import sys, urllib.parse as u
s = u.urlsplit(sys.argv[1]); q = u.parse_qsl(s.query, keep_blank_values=True)
q = [(k, "x" + v if k == "state" else v) for k, v in q]
print(u.urlunsplit(s._replace(query=u.urlencode(q))))' "$SIGNIN_CALLBACK")
callback "$W/r.jar" "$bad_cb"
[[ $HTTP_STATUS == 303 && $SIGNIN_DONE == /app/sign-in?login_error=login_expired ]] ||
  fail "a failed callback with return_to answered $HTTP_STATUS to '$SIGNIN_DONE', want /app/sign-in?login_error=login_expired"
grep -qiE '^set-cookie: __Host-salsa_return=;.*Max-Age=0' "$HDRS" || fail "a failed callback didn't clear __Host-salsa_return"

# Without return_to: as before (gate 10's sign_in wants the 303 to /), and no return cookie.
sign_in "$W/plain.jar" bob@example.test
[[ -z $(cookie "$W/plain.jar" __Host-salsa_return) ]] || fail "a sign-in without return_to left a __Host-salsa_return cookie"
echo "ok: return_to's refusals, a failed callback to /app/sign-in, and the old page's sign-in unchanged"
