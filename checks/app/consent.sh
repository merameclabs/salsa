#!/usr/bin/env bash
# The consent page in the app: a hosted MCP client's authorization request, read and decided through
# /api/v1/me/authorization-requests/{id}, as the app's consent page does it, black-box in login mode
# with the test IdP and sshd (gate 20's set-up: alice on dev-ssh and lab-ssh, bob on lab-ssh).
# - /oauth/authorize's 303 goes to /app/consent/ID, which the app serves.
# - alice reads it (authorization_request_get): the consent state, her two targets; read again,
#   the same. bob's read and decision are 404; an Authorization header is 401; a cross-site
#   request 403. A target alice didn't get is 400 naming /targets, and the request still waits.
# - Allowed, narrowed to dev-ssh (authorization_request_decide): the location has the code, state
#   and iss; the code is exchanged for a client token; the app is alice's, narrowed, in app_list;
#   the request is then 404. The next request is remembered: a redirect with a code at once.
# - bob denies one: access_denied. An unknown app's request is refused (invalid_client), as a
#   state of its own, then 404.
# - alice's consent is audited as consent.granted.
set -euo pipefail
source "$REPO_ROOT/checks/20-connector-tokens-runs-and-jobs/lib.sh"
trap cleanup19 EXIT

conn_env
export AU

me() { # COOKIE METHOD PATH [CURL ARGS...]: /api/v1/me/PATH with the cookie, same-origin
  local cookie=$1 m=$2 p=$3
  shift 3
  req "$m" "/api/v1/me/$p" -H "Cookie: __Host-salsa_session=$cookie" -H 'Sec-Fetch-Site: same-origin' "$@"
}
want() { # STATUS [JQ FILTER WHAT]
  [[ $HTTP_STATUS == "$1" ]] || fail "$LAST answered $HTTP_STATUS, want $1: $(head -c 400 "$RESP")"
  [[ -z ${2:-} ]] || jq -e "$2" "$RESP" >/dev/null || fail "$LAST: $3: $(head -c 800 "$RESP")"
}
JSONH=(-H 'Content-Type: application/json')
HC=https://app-c.example/cb
param() { # LOCATION NAME: the location's query parameter NAME
  python3 -I -c 'import sys, urllib.parse as u; print(u.parse_qs(u.urlsplit(sys.argv[1]).query).get(sys.argv[2], [""])[0])' "$1" "$2"
}

client_add con-app --redirect-uri "$HC" --display-name 'Consent App'

# --- The 303 goes to the app's page ---------------------------------------------------------------------
opj a1 authorize --client-id con-app --redirect-uri "$HC"
jqe a1 '.status == 303 and (.location | test("^/app/consent/[A-Za-z0-9_-]{43}$")) and (.request | length == 43)'
RID=$(jqr a1 .request)
VER=$(jqr a1 .verifier)
OSTATE=$(jqr a1 .state)
req GET "/app/consent/$RID"
want 200
grep -q 'id="app"' "$RESP" || fail "/app/consent/ID isn't the app's page: $(head -c 300 "$RESP")"
echo "ok: /oauth/authorize sends the browser to the app's consent page"

# --- Read: alice's alone ----------------------------------------------------------------------------------
me "$ALICE" GET "authorization-requests/$RID"
want 200 '.state == "consent" and .client.client_id == "con-app" and .client.name == "Consent App"
  and .client.kind == "registered" and .client.redirect_host == "app-c.example" and .client.loopback == false
  and .assurance == "registered" and .user.email == "alice@example.test" and .targets == ["dev-ssh", "lab-ssh"]
  and .scope == "mcp"' "alice's consent answer"
cp "$RESP" "$W/answer.json"
me "$ALICE" GET "authorization-requests/$RID"
want 200
cmp -s "$RESP" "$W/answer.json" || fail "a second read isn't the same answer: $(head -c 400 "$RESP")"
me "$BOB" GET "authorization-requests/$RID"
want 404 '.code == "not_found"' "bob's read"
me "$BOB" POST "authorization-requests/$RID" "${JSONH[@]}" --data-binary '{"decision": "allow"}'
want 404 '.code == "not_found"' "bob's decision"
req GET "/api/v1/me/authorization-requests/$RID" -H "Authorization: Bearer x"
want 401 '.code == "unauthenticated"' "an Authorization header"
req POST "/api/v1/me/authorization-requests/$RID" -H "Cookie: __Host-salsa_session=$ALICE" \
  -H 'Sec-Fetch-Site: cross-site' "${JSONH[@]}" --data-binary '{"decision": "allow"}'
want 403 '.code == "forbidden"' "a cross-site decision"
me "$ALICE" GET "authorization-requests/$RID?x=1"
want 400 '[.errors[].name] == ["x"]' "a query"
echo "ok: the request reads as alice's alone, by her sign-in alone"

# --- Decided: narrowed, with a code that works ------------------------------------------------------------
me "$ALICE" POST "authorization-requests/$RID" "${JSONH[@]}" --data-binary '{"decision": "allow", "targets": ["nope-ssh"]}'
want 400 '[.errors[].name] == ["/targets"]' "a target alice didn't get"
me "$ALICE" POST "authorization-requests/$RID" "${JSONH[@]}" --data-binary '{"decision": "deny", "targets": ["dev-ssh"]}'
want 400 '[.errors[].name] == ["/targets"]' "targets with a deny"
me "$ALICE" GET "authorization-requests/$RID"
want 200 '.state == "consent"' "the request still waits"
me "$ALICE" POST "authorization-requests/$RID" "${JSONH[@]}" --data-binary '{"decision": "allow", "targets": ["dev-ssh"]}'
want 200 '(keys == ["location"]) and (.location | startswith("https://app-c.example/cb?code="))' "the allow"
LOC=$(jq -r .location "$RESP")
CODE=$(param "$LOC" code)
[[ $(param "$LOC" state) == "$OSTATE" && $(param "$LOC" iss) == "$PUBLIC" ]] || fail "the location's state or iss: $LOC"
opj t1 token --form grant_type=authorization_code --form "code=$CODE" --form "redirect_uri=$HC" \
  --form "code_verifier=$VER" --form client_id=con-app --form "resource=$RES"
jqe t1 '.status == 200 and .body.token_type == "Bearer" and .body.scope == "mcp"'
me "$ALICE" GET "authorization-requests/$RID"
want 404 '.code == "not_found"' "the decided request"
me "$ALICE" GET apps
want 200 'any(.items[]; .client_id == "con-app" and .targets == ["dev-ssh"])' "the app, narrowed to dev-ssh"
echo "ok: allowed and narrowed through the API, its code exchanged, the app listed as alice's"

# --- Remembered, denied, refused --------------------------------------------------------------------------
opj a2 authorize --client-id con-app --redirect-uri "$HC"
me "$ALICE" GET "authorization-requests/$(jqr a2 .request)"
want 200 '.state == "redirect" and (.location | startswith("https://app-c.example/cb?code="))' "a remembered consent"
opj a3 authorize --client-id con-app --redirect-uri "$HC"
R3=$(jqr a3 .request)
me "$BOB" GET "authorization-requests/$R3"
want 200 '.state == "consent" and .targets == ["lab-ssh"]' "bob's consent answer"
me "$BOB" POST "authorization-requests/$R3" "${JSONH[@]}" --data-binary '{"decision": "deny"}'
want 200 '.location | startswith("https://app-c.example/cb?error=access_denied&")' "bob's deny"
opj a4 authorize --client-id con-nosuch --redirect-uri "$HC"
R4=$(jqr a4 .request)
me "$ALICE" GET "authorization-requests/$R4"
want 200 '.state == "refused" and .code == "invalid_client" and (.detail | contains("no app is registered as con-nosuch"))' "an unknown app"
me "$ALICE" GET "authorization-requests/$R4"
want 404
echo "ok: a remembered consent redirects at once, a deny is access_denied, an unknown app is refused"

audit_has consent.granted "^$AU\$" '.' '.client_id == "con-app"'
echo "ok: alice's consent audited as hers"
