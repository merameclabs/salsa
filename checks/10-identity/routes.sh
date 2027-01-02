#!/usr/bin/env bash
# Gate 10: a scan of the route table. `salsa routes --json` prints the table the router is built
# from.
# - Login mode: every `login` route answers 401 with the envelope without a session, and reaches its
#   handler with one; the `public` routes are exactly those listed below; paths outside the table
#   are 404.
# - Both modes: every `token` route answers 401 without a token (or 405 for a method it doesn't
#   serve). `token` is a service principal's DPoP-bound token, and login mode has the agent routes
#   too.
# - Login mode's public routes include the authorization server's (its two metadata documents and
#   /oauth/authorize). Its consent and grants, and the connector tokens, are the contract's
#   operations under /api/v1/me/, as are the passkeys.
set -euo pipefail
source "$REPO_ROOT/checks/10-identity/lib.sh"
trap login_cleanup EXIT

"$SALSA_BIN" routes --json >"$W/routes.json" || fail "salsa routes --json failed"
"$SALSA_BIN" routes --dev --json >"$W/dev-routes.json" || fail "salsa routes --dev --json failed"
for f in routes dev-routes; do
  jq -e '(keys == ["routes"]) and (.routes | length > 0) and all(.routes[]; (keys == ["access", "method", "path"])
      and (.method | IN("GET", "POST", "PUT", "PATCH", "DELETE", "ANY")) and (.path | startswith("/")))' \
    "$W/$f.json" >/dev/null || fail "$f.json isn't a route table: $(head -c 400 "$W/$f.json")"
done
jq -e 'all(.routes[]; .access | IN("public", "login", "token"))' "$W/routes.json" >/dev/null ||
  fail "login mode has routes outside public, login and token: $(cat "$W/routes.json")"
jq -e 'all(.routes[]; .access | IN("public", "open", "token"))' "$W/dev-routes.json" >/dev/null ||
  fail "dev mode has routes outside public, open and token: $(cat "$W/dev-routes.json")"

# The public routes are exactly the list below. Beside the page, /healthz and the OIDC sign-in, it
# has the passkey sign-in, the redeem and /swp, which a ticket in its first frame authorizes, the
# token endpoint, the authorization server, /swp/live, which a view ticket in its first frame
# authorizes from any origin, the web application (`/app`, its deep links and its assets), the
# sign-in methods and first run (GET /auth/methods, POST /auth/setup/start and /auth/setup/finish),
# GET /version (which build is serving), the iframe page and its WebSocket (GET /embed/frame, framed
# by [embed]'s origins alone, and GET /swp/embed, which only an embed ticket in its first frame
# authorizes), the app's service worker (GET /app/sw.js, a file of the app's), its manifest and
# icons (GET /app/manifest.webmanifest and /app/icons/{file}), the Teams bot's messaging endpoint
# (POST /teams/messages, whose requests carry the Bot Framework's own tokens), Slack's and Discord's
# (POST /slack/events and POST /discord/interactions, each request signed by the platform), the
# Salsa client's (POST /client/enrol, whose code is its credential, GET /client/link and
# /client/stream/{id}, which its token authorizes, and GET /download/{file}, its builds), and
# another node's hello (POST /cluster/hello, whose signature by that node's key in the store is its
# credential, and POST /cluster/live, POST /cluster/client and POST /cluster/recording, which only a
# connection that hello marked may ask); and its login and token routes are there. GET /readyz is a
# load balancer's readiness check, as public as /healthz. POST /api/tokens takes Guacamole's
# encrypted JSON, whose blob, signed and encrypted under [guacamole_json]'s key, is its credential;
# and at Guacamole's own addresses, POST /guacamole/api/tokens, and GET /guacamole and /guacamole/,
# the iframe page, which reads Guacamole's address and holds no credential of its own.
public=$(jq -c '[.routes[] | select(.access == "public") | "\(.method) \(.path)"] | sort' "$W/routes.json")
# (A file address: its code, checked by the handler, is the credential of a computer with no sign-in.)
want='["ANY /f/{code}","ANY /f/{code}/","ANY /f/{code}/{*rest}",'
want+='"GET /","GET /.well-known/oauth-authorization-server","GET /.well-known/oauth-protected-resource/mcp",'
want+='"GET /app","GET /app/","GET /app/assets/{*path}","GET /app/icons/{file}","GET /app/manifest.webmanifest","GET /app/sw.js","GET /app/{*path}",'
# (GET / sends the browser to the app.)
want+='"GET /auth/methods","GET /auth/oidc/callback","GET /auth/oidc/start",'
want+='"GET /client/link","GET /client/stream/{id}","GET /download/{file}",'
want+='"GET /embed/frame","GET /guacamole","GET /guacamole/","GET /healthz",'
# (Salsa's licence and its third-party notices, which go with every copy: as public as the download.)
want+='"GET /licences/{file}",'
want+='"GET /oauth/authorize","GET /readyz","GET /swp","GET /swp/embed","GET /swp/live","GET /version","POST /api/ticket","POST /api/tokens",'
# (An invitation's link, used with a new passkey.)
want+='"POST /auth/invite/finish","POST /auth/invite/start",'
want+='"POST /auth/passkey/finish","POST /auth/passkey/start","POST /auth/setup/finish","POST /auth/setup/start",'
want+='"POST /client/enrol","POST /cluster/client","POST /cluster/hello","POST /cluster/live","POST /cluster/recording","POST /discord/interactions","POST /guacamole/api/tokens","POST /oauth/token","POST /slack/events","POST /teams/messages"]'
[[ $public == "$want" ]] || fail "login mode's public routes are $public, want $want"
for r in "POST /auth/logout"; do
  jq -e --arg r "$r" 'any(.routes[]; "\(.method) \(.path)" == $r and .access == "login")' "$W/routes.json" >/dev/null ||
    fail "login mode has no login route $r"
done
for r in "ANY /api/v1" "ANY /api/v1/" "ANY /api/v1/{*rest}" "ANY /mcp"; do
  jq -e --arg r "$r" 'any(.routes[]; "\(.method) \(.path)" == $r and .access == "token")' "$W/routes.json" >/dev/null ||
    fail "login mode has no token route $r"
done
jq -e 'any(.routes[]; .method == "POST" and .path == "/oauth/token" and .access == "public")' "$W/dev-routes.json" \
  >/dev/null || fail "dev mode has no public POST /oauth/token"

# A path with its parameters filled in.
concrete() {
  sed -e 's#{id}#s-000000000000000000000000#g' -e 's#{[*][a-z_]*}#x#g' -e 's#{[a-z_]*}#x#g' <<<"$1"
}
# Each route's methods, ANY as GET and POST.
methods() { if [[ $1 == ANY ]]; then echo GET POST; else echo "$1"; fi; }

login_env
headers=(-H 'Sec-Fetch-Site: same-origin' -H "Origin: $PUBLIC")
n=0
lt=0
while IFS=$'\t' read -r method path access; do
  for m in $(methods "$method"); do
    p=$(concrete "$path")
    body=()
    [[ $m == POST ]] && body=(-d '')
    req "$m" "$p" "${headers[@]}" "${body[@]}"
    case $access in
      login)
        [[ $HTTP_STATUS == 401 ]] || fail "$m $p answered $HTTP_STATUS without a session, want 401"
        envelope unauthenticated
        n=$((n + 1))
        ;;
      public)
        [[ $HTTP_STATUS != 401 && $HTTP_STATUS != 403 ]] || fail "public $m $p answered $HTTP_STATUS"
        ;;
      token)
        # 405 with no body is a method the route doesn't serve (GET /mcp): no access either.
        if [[ $HTTP_STATUS == 401 ]]; then
          lt=$((lt + 1))
        elif [[ $HTTP_STATUS != 405 || -s $RESP ]]; then
          fail "login mode: $m $p answered $HTTP_STATUS without a token, want 401"
        fi
        ;;
    esac
  done
done < <(jq -r '.routes[] | [.method, .path, .access] | @tsv' "$W/routes.json")
((lt > 0)) || fail "login mode's table has no token routes"

# With a session, every login route reaches its handler: not 401, 404 or 405. Signing out comes
# last. A 404 counts as reached when it is the handler's own, the API's not_found envelope, never
# the router's plain "not found" for a path outside the table (as the Rust route test's `reached`):
# a recording's routes answer an unknown recording so.
sign_in "$W/alice.jar" alice@example.test
while IFS=$'\t' read -r method path; do
  for m in $(methods "$method"); do
    p=$(concrete "$path")
    [[ "$m $p" == "POST /auth/logout" ]] && continue
    body=()
    [[ $m == POST ]] && body=(-d '')
    req "$m" "$p" -b "$W/alice.jar" "${headers[@]}" "${body[@]}"
    if [[ $HTTP_STATUS == 404 ]] && jq -e '.error.code == "not_found"' "$RESP" >/dev/null 2>&1; then
      continue
    fi
    [[ $HTTP_STATUS != 401 && $HTTP_STATUS != 404 && $HTTP_STATUS != 405 ]] ||
      fail "$m $p answered $HTTP_STATUS with a session"
  done
done < <(jq -r '.routes[] | select(.access == "login") | [.method, .path] | @tsv' "$W/routes.json")
req POST /auth/logout -b "$W/alice.jar" "${headers[@]}" -d ''
[[ $HTTP_STATUS == 204 ]] || fail "POST /auth/logout answered $HTTP_STATUS with a session"

# The contract's operations, under the token route /api/v1/{*rest}, are what a browser asks, with
# its session: 401 with the contract's problem without one. Each CONTRACT line is METHOD PATH and
# what bob's session gets there below (a POST's empty body is refused, an unknown id is 404, a lift
# reads no body).
OLD='^/api/(session|targets|launch|recordings|approvals|agents|passkeys)(/|$)|^/api/oauth/'
for f in routes dev-routes; do
  jq -e --arg old "$OLD" 'all(.routes[]; .path | test($old) | not)' "$W/$f.json" >/dev/null ||
    fail "$f.json still has one of the old page's routes: $(jq -c --arg old "$OLD" '[.routes[] | select(.path | test($old)) | .path]' "$W/$f.json")"
done
REQ=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA
CONTRACT=(
  "GET /api/v1/me 200"
  "GET /api/v1/targets 200"
  "POST /api/v1/launches 400"
  "GET /api/v1/recordings 200"
  "GET /api/v1/me/approvals 200"
  "GET /api/v1/me/approvals/ap-000000000000000000000000 404"
  "POST /api/v1/me/approvals/ap-000000000000000000000000 400"
  "GET /api/v1/me/approvals/ap-000000000000000000000000/screen 404"
  "GET /api/v1/me/passkeys 200"
  "GET /api/v1/me/authorization-requests/$REQ 404"
  "POST /api/v1/me/authorization-requests/$REQ 400"
  "GET /api/v1/me/apps 200"
  "GET /api/v1/me/connector-tokens 200"
  "POST /api/v1/me/agents/sp-000000000000000000000000/kill 404"
  "POST /api/v1/me/agents/sp-000000000000000000000000/lift 404"
  "GET /api/v1/me/agent-sessions 200"
  "POST /api/v1/me/agent-sessions/sh-000000000000000000000000/lease 400"
)
for r in "${CONTRACT[@]}"; do
  read -r m p _ <<<"$r"
  body=()
  [[ $m == POST ]] && body=(-d '')
  req "$m" "$p" "${headers[@]}" "${body[@]}"
  [[ $HTTP_STATUS == 401 ]] || fail "$m $p answered $HTTP_STATUS without a session, want 401"
  problem unauthenticated
done

# Paths outside the table are 404, signed in or not.
sign_in "$W/bob.jar" bob@example.test
for p in /api/v1/me /api/v1/targets; do
  req GET "$p" -b "$W/bob.jar" "${headers[@]}"
  [[ $HTTP_STATUS == 200 ]] || fail "GET $p answered $HTTP_STATUS with bob's session, want 200"
done
# With a session, a launch reaches launch_create: an empty body is its 400, not 401, 404 or 405.
req POST /api/v1/launches -b "$W/bob.jar" "${headers[@]}" -d ''
[[ $HTTP_STATUS == 400 ]] || fail "POST /api/v1/launches answered $HTTP_STATUS with bob's session, want 400"
problem invalid_request
# And so does each of the contract's operations: its own answer.
for r in "${CONTRACT[@]}"; do
  read -r m p want <<<"$r"
  body=()
  [[ $m == POST ]] && body=(-d '')
  req "$m" "$p" -b "$W/bob.jar" "${headers[@]}" "${body[@]}"
  [[ $HTTP_STATUS == "$want" ]] || fail "$m $p answered $HTTP_STATUS with bob's session, want $want: $(head -c 300 "$RESP")"
  case $want in
    400) problem invalid_request ;;
    404) problem not_found ;;
  esac
done
for p in /api/dev/sessions/s-000000000000000000000000/snapshot /api/nothing /auth/nothing /oauth/nothing \
  /index.html /api/session /api/targets /api/launch /api/recordings /api/recordings/s-000000000000000000000000/cast \
  /api/recordings/s-000000000000000000000000/records "/api/recordings/s-000000000000000000000000/lines?first=0&count=1" \
  /api/approvals /api/approvals/ap-000000000000000000000000 \
  /api/approvals/ap-000000000000000000000000/screen /api/agents /api/agents/sessions \
  /api/passkeys /api/oauth/grants /api/oauth/connector-tokens "/api/oauth/requests/$REQ"; do
  for jar in "$W/bob.jar" "$W/none.jar"; do
    req GET "$p" -b "$jar" "${headers[@]}"
    [[ $HTTP_STATUS == 404 ]] || fail "GET $p answered $HTTP_STATUS, want 404"
  done
done
for jar in "$W/bob.jar" "$W/none.jar"; do
  for r in '/api/launch {"target":"dev-ssh"}' '/api/approvals/ap-000000000000000000000000 {"decision":"confirm"}' \
    '/api/agents/kill {"id":"dev"}' '/api/agents/lift {"id":"dev"}' \
    '/api/agents/sessions/sh-000000000000000000000000/lease {"op":"pause"}'; do
    req POST "${r%% *}" -b "$jar" "${headers[@]}" -H 'Content-Type: application/json' --data "${r#* }"
    [[ $HTTP_STATUS == 404 ]] || fail "POST ${r%% *} answered $HTTP_STATUS, want 404"
  done
  for p in /api/passkeys/register/start /api/passkeys/register/finish /api/passkeys/remove /api/oauth/grants/revoke \
    /api/oauth/connector-tokens /api/oauth/connector-tokens/revoke "/api/oauth/requests/$REQ"; do
    req POST "$p" -b "$jar" "${headers[@]}" -H 'Content-Type: application/json' --data '{"id":"x"}'
    [[ $HTTP_STATUS == 404 ]] || fail "POST $p answered $HTTP_STATUS, want 404"
  done
done
salsa_stop || fail "login mode didn't stop cleanly"

# Dev mode: every token route refuses a request without a token; the others don't ask for one.
salsa_start
BASE=$SALSA_URL
t=0
while IFS=$'\t' read -r method path access; do
  for m in $(methods "$method"); do
    p=$(concrete "$path")
    body=()
    [[ $m == POST ]] && body=(-H 'Content-Type: application/json' -d '{}')
    req "$m" "$p" "${body[@]}"
    case $access in
      token)
        # 405 with no body is a method the route doesn't serve (GET /mcp): no access either.
        if [[ $HTTP_STATUS == 401 ]]; then
          t=$((t + 1))
        elif [[ $HTTP_STATUS != 405 || -s $RESP ]]; then
          fail "dev mode: $m $p answered $HTTP_STATUS without the token, want 401"
        fi
        ;;
      *)
        [[ $HTTP_STATUS != 401 && $HTTP_STATUS != 403 ]] || fail "dev mode: $access $m $p answered $HTTP_STATUS"
        ;;
    esac
  done
done < <(jq -r '.routes[] | select(.path != "/swp") | [.method, .path, .access] | @tsv' "$W/dev-routes.json")
((t > 0)) || fail "dev mode's table has no token routes"
echo "ok: $n login, $lt login-mode token and $t dev-mode token requests refused"
