#!/usr/bin/env bash
# Gate 19: the authorization code flow with registered clients, through oauth.py, a scripted
# client, in login mode with the test IdP. No /mcp here: mcp.sh drives the tokens.
# - A whole flow: the 303 to /app/consent/ID (the app's consent page), the consent answer (again
#   for the same user, 404 for another), allow, the redirect's code, state and iss in that order,
#   a loopback redirect's port ignored, the token answer exactly, the client token's claims, and
#   the logs and audit entries.
# - /oauth/authorize's 400s; the consent operations' 404, and their refusals invalid_client and
#   invalid_redirect_uri, each dropping the request. The consent API is the contract's
#   authorization_request_get and _decide, and the grants API its app_list and app_revoke (the old
#   page's /api/oauth/requests/ID and /api/oauth/grants are gone).
# - Error redirects: unsupported_response_type, invalid_request, invalid_target (and an uppercase
#   host accepted), consent_required, access_denied.
# - Remembered consent: an https redirect gets its code at once, prompt=consent asks again,
#   prompt=none takes the grant, a loopback redirect always asks.
# - The token endpoint's table, each error with its logged check and reason; a replayed code and a
#   replayed refresh token each revoke the grant; rotation.
# - The grants API: the caller's grants, another user's 404, a revoke without If-Match 428,
#   revoking, and its audit entry; a code taken before its grant was revoked is refused (check 7).
#   Each grant ends with `targets`, null for these grants, whose consent named none.
set -euo pipefail
source "$REPO_ROOT/checks/19-mcp-authorization-server/lib.sh"
trap cleanup19 EXIT

oauth_env
oauth_serve # this script's 78 requests go through one oauth.py, each in its turn, as before
client_add app-a --redirect-uri http://127.0.0.1/callback --display-name "App A"
A=$MC
client_add app-b --redirect-uri https://app-b.example/cb --display-name "App B"
B=$MC
cookie_of alice@example.test
ALICE=$COOKIE
cookie_of bob@example.test
BOB=$COOKIE
AU=$(user_id alice@example.test)
ISS_Q=$(python3 -I -c 'import sys, urllib.parse; print(urllib.parse.quote(sys.argv[1], safe=""))' "$PUBLIC")
LOOP=http://127.0.0.1:43210/callback
HB=https://app-b.example/cb

oerr() { # NAME STATUS ERROR: an OAuth error answer of the token endpoint (oauth.py token/refresh)
  jqe "$1" '.status == ($s | tonumber) and (.body | type == "object") and (.body | keys == ["error", "error_description"])
    and .body.error == $e and (.body.error_description | type == "string" and length > 0)
    and (.headers["cache-control"] // "" | test("no-store"))' --arg s "$2" --arg e "$3"
}
expired() { # NAME: the consent operations' 404: unknown, expired, decided or another user's (the
  # old page's route answered it as 410 authorization_expired)
  jqe "$1" '.status == 404 and .body.code == "not_found" and .body.status == 404 and .body.retryable == false
    and (.body.detail | test("unknown, expired or already decided"))'
}
apierr() { # NAME STATUS CODE: the contract's problem details
  jqe "$1" '.status == ($s | tonumber) and .body.status == ($s | tonumber) and .body.code == $c
    and .body.retryable == false and (.body.detail | type == "string" and length > 0)' --arg s "$2" --arg c "$3"
}
refusal() { # NAME CODE: the client's refusal, the consent answer's state refused (the old page's
  # route answered it as a 400 with CODE)
  jqe "$1" '.status == 200 and (.body | keys_unsorted == ["state", "code", "detail"]) and .body.state == "refused"
    and .body.code == $c and (.body.detail | type == "string" and length > 0)' --arg c "$2"
}
redirect_err() { # NAME ERROR REDIRECT: the consent API answered a redirect with ERROR, state and iss
  jqe "$1" '.request.status == 200 and .request.body.state == "redirect"
    and (.request.body.location | startswith($r + "?"))
    and .params.error == [$e] and (.params.error_description | length == 1)
    and .params.state == [.state] and .params.iss == [$i] and (.params | has("code") | not)' \
    --arg e "$2" --arg r "$3" --arg i "$PUBLIC"
}
code_of() { loc_param "$1" code; }

# 1. A whole flow: app-a, alice, a loopback redirect on a port its registration doesn't have.
mark
opj a1 authorize --client-id app-a --redirect-uri "$LOOP"
jqe a1 '.status == 303 and (.location | test("^/app/consent/[A-Za-z0-9_-]{43}$")) and (.request | length == 43)'
since_has 'authorization requested' 'client_id="?app-a' 'redirect_host="?127\.0\.0\.1' ||
  fail "no 'authorization requested' log line for app-a"
RID=$(jqr a1 .request)
STATE1=$(jqr a1 .state)
VER1=$(jqr a1 .verifier)
WANT_CONSENT='{"state": "consent", "client": {"client_id": "app-a", "kind": "registered", "name": "App A",
  "host": null, "redirect_host": "127.0.0.1:43210", "loopback": true}, "assurance": "loopback",
  "user": {"email": "alice@example.test"}, "targets": ["dev-ssh"], "scope": "mcp"}'
opj r1 request --cookie="$ALICE" -- "$RID"
jqe r1 ".status == 200 and .body == $WANT_CONSENT"
opj r1again request --cookie="$ALICE" -- "$RID"
jqe r1again ".status == 200 and .body == $WANT_CONSENT"
opj r1bob request --cookie="$BOB" -- "$RID"
expired r1bob
opj d1 decide --cookie="$ALICE" -- "$RID" allow
jqe d1 '.status == 200 and (.body | keys == ["location"])
  and (.body.location | test("^http://127\\.0\\.0\\.1:43210/callback\\?code=[A-Za-z0-9_-]{43}&state=" + $s + "&iss=" + $i + "$"))' \
  --arg s "$STATE1" --arg i "$ISS_Q"
CODE1=$(jq -r '.body.location | capture("code=(?<c>[^&]+)").c' "$W/d1.json")
since_has 'code issued' 'client_id="?app-a' || fail "no 'code issued' line for app-a"
opj d1again decide --cookie="$ALICE" -- "$RID" allow
expired d1again
mark
opj t1 token --form grant_type=authorization_code --form "code=$CODE1" --form "redirect_uri=$LOOP" \
  --form "code_verifier=$VER1" --form client_id=app-a --form "resource=$RES"
jqe t1 '.status == 200 and (.headers["cache-control"] | test("no-store")) and (.headers["content-type"] | startswith("application/json"))
  and (.body | keys_unsorted == ["access_token", "token_type", "expires_in", "scope", "refresh_token"])
  and .body.token_type == "Bearer" and .body.expires_in == 600 and .body.scope == "mcp"
  and (.body.refresh_token | test("^[A-Za-z0-9_-]{43}$"))'
TOKEN_A=$(jqr t1 .body.access_token)
REFRESH_A=$(jqr t1 .body.refresh_token)
opj c1 claims "$TOKEN_A"
jqe c1 '(keys | sort) == (["act", "assurance", "aud", "client", "exp", "grant", "iat", "jti", "scope", "sub"])
  and .aud == $r and .sub == $u and .act == {"sub": "app-a"} and .client == $a
  and (.grant | test("^g-[0-9a-f]{24}$")) and .assurance == "loopback" and .scope == "mcp"
  and (.jti | test("^[A-Za-z0-9_-]{22}$")) and ((.exp | fromdateiso8601) - (.iat | fromdateiso8601) == 600)' \
  --arg r "$RES" --arg u "$AU" --arg a "$A"
GRANT_A=$(jqr c1 .grant)
since_has 'token issued' "principal=\"?$A/for:$AU" 'grant_type="?authorization_code' "grant=\"?$GRANT_A" ||
  fail "no 'token issued' line for $A/for:$AU with grant_type authorization_code"
audit_has consent.granted "^$AU\$" "^$GRANT_A\$" ".client == \"$A\" and .client_id == \"app-a\" and .assurance == \"loopback\" and (keys | length == 3)"
echo "ok: a whole flow, its token and its claims"

# 2. /oauth/authorize's own refusals: 400 text, never a redirect.
bad_authz() { # NAME ARGS...
  local name=$1
  shift
  opj "$name" authorize "$@"
  jqe "$name" '.status == 400 and (.content_type | startswith("text/plain"))
    and (.body | startswith("invalid authorization request: ")) and .location == null'
}
bad_authz z-noclient --client-id app-a --redirect-uri "$LOOP" --omit client_id
bad_authz z-noredirect --client-id app-a --redirect-uri "$LOOP" --omit redirect_uri
bad_authz z-twice --client-id app-a --redirect-uri "$LOOP" --dup state=again
bad_authz z-http --client-id app-a --redirect-uri http://example.com/cb
bad_authz z-frag --client-id app-a --redirect-uri "$HB#frag"
bad_authz z-name --client-id 'App A' --redirect-uri "$LOOP"
echo "ok: /oauth/authorize's 400s"

# 3. The consent API's own refusals, each dropping the request.
opj q-unknown request --cookie="$ALICE" -- "$(python3 -I -c 'import secrets; print(secrets.token_urlsafe(32)[:43])')"
expired q-unknown
mark
opj q-nosuch flow --cookie="$ALICE" --client-id nosuch --redirect-uri "$HB" --no-exchange
jq -e '.request.status == 200' "$W/q-nosuch.json" >/dev/null || fail "an unknown client: $(head -c 400 "$W/q-nosuch.json")"
jq '.request' "$W/q-nosuch.json" >"$W/q-nosuch-r.json"
refusal q-nosuch-r invalid_client
since_has 'client refused' 'client_id="?nosuch' 'reason="?unknown' || fail "no 'client refused' line with reason unknown"
opj q-nosuch2 request --cookie="$ALICE" -- "$(jqr q-nosuch .authorize.request)"
expired q-nosuch2
opj q-evil flow --cookie="$ALICE" --client-id app-b --redirect-uri https://evil.example/cb --no-exchange
jq '.request' "$W/q-evil.json" >"$W/q-evil-r.json"
refusal q-evil-r invalid_redirect_uri
opj q-evil2 request --cookie="$ALICE" -- "$(jqr q-evil .authorize.request)"
expired q-evil2
opj q-path flow --cookie="$ALICE" --client-id app-a --redirect-uri http://127.0.0.1:5/other --no-exchange
jq '.request' "$W/q-path.json" >"$W/q-path-r.json"
refusal q-path-r invalid_redirect_uri
opj q-https flow --cookie="$ALICE" --client-id app-b --redirect-uri https://app-b.example:8443/cb --no-exchange
jq '.request' "$W/q-https.json" >"$W/q-https-r.json"
refusal q-https-r invalid_redirect_uri
echo "ok: the consent API's 404, invalid_client and invalid_redirect_uri"

# 4. Error redirects (app-b, no grant yet).
opj e-type flow --cookie="$ALICE" --client-id app-b --redirect-uri "$HB" --param response_type=token --no-exchange
redirect_err e-type unsupported_response_type "$HB"
opj e-nochal flow --cookie="$ALICE" --client-id app-b --redirect-uri "$HB" --omit code_challenge --no-exchange
redirect_err e-nochal invalid_request "$HB"
opj e-plain flow --cookie="$ALICE" --client-id app-b --redirect-uri "$HB" --param code_challenge_method=plain --no-exchange
redirect_err e-plain invalid_request "$HB"
opj e-nometh flow --cookie="$ALICE" --client-id app-b --redirect-uri "$HB" --omit code_challenge_method --no-exchange
redirect_err e-nometh invalid_request "$HB"
opj e-short flow --cookie="$ALICE" --client-id app-b --redirect-uri "$HB" --param code_challenge=short --no-exchange
redirect_err e-short invalid_request "$HB"
opj e-res flow --cookie="$ALICE" --client-id app-b --redirect-uri "$HB" --resource https://other.example/mcp --no-exchange
redirect_err e-res invalid_target "$HB"
opj e-slash flow --cookie="$ALICE" --client-id app-b --redirect-uri "$HB" --resource "$RES/" --no-exchange
redirect_err e-slash invalid_target "$HB"
opj e-none flow --cookie="$ALICE" --client-id app-b --redirect-uri "$HB" --prompt none --no-exchange
redirect_err e-none consent_required "$HB"
UPPER=$(sed 's#^https://localhost#HTTPS://LOCALHOST#' <<<"$RES")
opj e-upper flow --cookie="$ALICE" --client-id app-b --redirect-uri "$HB" --resource "$UPPER" --decision none
jqe e-upper '.request.status == 200 and .request.body.state == "consent"
  and .request.body.client == {"client_id": "app-b", "kind": "registered", "name": "App B", "host": null,
    "redirect_host": "app-b.example", "loopback": false} and .request.body.assurance == "registered"'
opj e-deny flow --cookie="$ALICE" --client-id app-b --redirect-uri "$HB" --decision deny
jqe e-deny '.decide.status == 200 and .params.error == ["access_denied"] and (.params.error_description | length == 1)
  and .params.state == [.state] and .params.iss == [$i] and (.params | has("code") | not)' --arg i "$PUBLIC"
echo "ok: the error redirects"

# 5. Remembered consent.
mark
flow b1 "$ALICE" app-b "$HB"
jqe b1 '.request.body.state == "consent" and .decide.status == 200 and .token.status == 200
  and (.token.body.refresh_token | type == "string")'
since_has 'consent granted' 'client_id="?app-b' 'assurance="?registered' || fail "no 'consent granted' line for app-b"
TOKEN_B1=$TOKEN
REFRESH_B1=$REFRESH
opj cb1 claims "$TOKEN_B1"
GRANT_B=$(jqr cb1 .grant)
jqe cb1 '.assurance == "registered" and .act == {"sub": "app-b"} and .client == $b' --arg b "$B"
flow b2 "$ALICE" app-b "$HB"
jqe b2 '.request.status == 200 and .request.body.state == "redirect" and .decide == null
  and (.params.code | length == 1) and .params.state == [.state] and .token.status == 200'
opj cb2 claims "$TOKEN"
jqe cb2 '.grant == $g' --arg g "$GRANT_B"
flow b3 "$ALICE" app-b "$HB" --prompt consent --decision none
jqe b3 '.request.body.state == "consent"'
flow b4 "$ALICE" app-b "$HB" --prompt none
jqe b4 '.request.body.state == "redirect" and (.params.code | length == 1) and .token.status == 200'
flow a2 "$ALICE" app-a "$LOOP" --decision none
jqe a2 '.request.body.state == "consent"'
flow a3 "$ALICE" app-a "$LOOP" --prompt none --no-exchange
redirect_err a3 consent_required "$LOOP"
echo "ok: remembered consent"

# 6. The token endpoint's table, each with a fresh code from app-b's remembered consent.
fresh() { # NAME: a code of app-b for alice, not exchanged; sets CODE and VER
  opj "$1" flow --cookie="$ALICE" --client-id app-b --redirect-uri "$HB" --no-exchange
  CODE=$(code_of "$1")
  VER=$(jqr "$1" .verifier)
  [[ -n $CODE ]] || fail "$1: no code: $(head -c 400 "$W/$1.json")"
}
tokreq() { # NAME FORM-ARGS...
  local name=$1
  shift
  opj "$name" token "$@"
}
good=(--form grant_type=authorization_code --form "redirect_uri=$HB" --form client_id=app-b --form "resource=$RES")
fresh k1
mark
tokreq k-noclient --form grant_type=authorization_code --form "code=$CODE" --form "redirect_uri=$HB" --form "code_verifier=$VER"
oerr k-noclient 400 invalid_request
refused token request request
mark
tokreq k-secret "${good[@]}" --form "code=$CODE" --form "code_verifier=$VER" --form client_secret=s3cret
oerr k-secret 401 invalid_client
refused token request request
mark
tokreq k-basic "${good[@]}" --form "code=$CODE" --form "code_verifier=$VER" --header 'Authorization=Basic YXBwLWI6eA=='
oerr k-basic 401 invalid_client
refused token request request
# Checks 1's refusals didn't take the code.
tokreq k-ok "${good[@]}" --form "code=$CODE" --form "code_verifier=$VER"
jqe k-ok '.status == 200'
mark
tokreq k-unknown "${good[@]}" --form code=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA --form "code_verifier=$VER"
oerr k-unknown 400 invalid_grant
refused token code unknown
fresh k2
mark
tokreq k-client --form grant_type=authorization_code --form "code=$CODE" --form "redirect_uri=$HB" \
  --form "code_verifier=$VER" --form client_id=app-a --form "resource=$RES"
oerr k-client 400 invalid_grant
refused token code client
fresh k3
mark
tokreq k-redirect --form grant_type=authorization_code --form "code=$CODE" --form "redirect_uri=$HB/" \
  --form "code_verifier=$VER" --form client_id=app-b --form "resource=$RES"
oerr k-redirect 400 invalid_grant
refused token code redirect_uri
fresh k4
mark
tokreq k-pkce "${good[@]}" --form "code=$CODE" --form "code_verifier=$(python3 -I -c 'import secrets; print(secrets.token_urlsafe(32))')"
oerr k-pkce 400 invalid_grant
refused token code pkce
fresh k5
mark
tokreq k-res --form grant_type=authorization_code --form "code=$CODE" --form "redirect_uri=$HB" \
  --form "code_verifier=$VER" --form client_id=app-b --form resource=https://other.example/mcp
oerr k-res 400 invalid_target
refused token code resource
tokreq k-grant --form grant_type=password
oerr k-grant 400 unsupported_grant_type
echo "ok: the authorization_code checks, in order"

# A replayed code revokes the grant: the earlier refresh token is gone with it.
fresh k6
tokreq k-first "${good[@]}" --form "code=$CODE" --form "code_verifier=$VER"
jqe k-first '.status == 200'
mark
tokreq k-replay "${good[@]}" --form "code=$CODE" --form "code_verifier=$VER"
oerr k-replay 400 invalid_grant
refused token code replayed
since_has 'grant revoked' "grant=\"?$GRANT_B" 'reason="?replay' || fail "no 'grant revoked' line for $GRANT_B"
audit_has consent.revoked "^$B/for:$AU\$" "^$GRANT_B\$" ".client == \"$B\" and .client_id == \"app-b\" and .reason == \"replay\""
opj k-old refresh --client-id app-b --refresh-token="$REFRESH_B1"
oerr k-old 400 invalid_grant
flow k-again "$ALICE" app-b "$HB" --decision none
jqe k-again '.request.body.state == "consent"'
echo "ok: a replayed code revokes the grant"

# Refresh: rotation, its checks, and a replay that revokes the grant.
flow r0 "$ALICE" app-b "$HB"
R1=$REFRESH
mark
opj r-unknown refresh --client-id app-b --refresh-token AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA
oerr r-unknown 400 invalid_grant
refused token refresh unknown
opj r-client refresh --client-id app-a --refresh-token="$R1"
oerr r-client 400 invalid_grant
refused token refresh client
opj r-res refresh --client-id app-b --refresh-token="$R1" --param resource=https://other.example/mcp
oerr r-res 400 invalid_target
opj r-noclient refresh --client-id app-b --refresh-token="$R1" --omit client_id
oerr r-noclient 400 invalid_request
opj r1 refresh --client-id app-b --refresh-token="$R1"
jqe r1 '.status == 200 and (.body | keys_unsorted == ["access_token", "token_type", "expires_in", "scope", "refresh_token"])
  and .body.token_type == "Bearer" and .body.expires_in == 600 and .body.refresh_token != $r' --arg r "$R1"
R2=$(jqr r1 .body.refresh_token)
opj cr1 claims "$(jqr r1 .body.access_token)"
GRANT_R=$(jqr cr1 .grant)
jqe cr1 '.client == $b and .assurance == "registered"' --arg b "$B"
since_has 'token issued' 'grant_type="?refresh_token' || fail "no 'token issued' line for the refresh_token grant"
mark
opj r-replay refresh --client-id app-b --refresh-token="$R1"
oerr r-replay 400 invalid_grant
refused token refresh replayed
opj r-after refresh --client-id app-b --refresh-token="$R2"
oerr r-after 400 invalid_grant
audit_has consent.revoked "^$B/for:$AU\$" "^$GRANT_R\$" '.reason == "replay"'
echo "ok: refresh rotation, its checks, and a replay"

# 7. The grants API.
flow g0 "$ALICE" app-b "$HB"
opj g-alice grants --cookie="$ALICE"
# app-a's grant (step 1) and app-b's (g0) may be made within one second, since this script takes
# about one: the order (newest first: by created_at, descending, then id) is checked as that rule,
# not as the order they were made in, and app-b's is never the older.
jqe g-alice '(.body.items | INDEX(.client_id)) as $of
  | .status == 200 and (.body | keys == ["items", "next_cursor"]) and .body.next_cursor == null
  and (.body.items | length == 2)
  and all(.body.items[]; keys_unsorted == ["id", "client_id", "name", "kind", "assurance", "created_at", "last_used_at",
    "targets", "agent", "sessions", "jobs", "killed", "etag"])
  and all(.body.items[]; .targets == null)
  and ($of | keys == ["app-a", "app-b"]) and $of["app-b"].created_at >= $of["app-a"].created_at
  and (.body.items | .[0].created_at > .[1].created_at or (.[0].created_at == .[1].created_at and .[0].id < .[1].id))
  and all(.body.items[]; .created_at | test("^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$"))
  and $of["app-a"].id == $ga and $of["app-a"].name == "App A" and $of["app-a"].kind == "registered"
  and $of["app-a"].assurance == "loopback" and ($of["app-a"].last_used_at | type == "string")' --arg ga "$GRANT_A"
opj g-bob grants --cookie="$BOB"
jqe g-bob '.status == 200 and .body == {"items": [], "next_cursor": null}'
opj g-bobrevoke revoke --cookie="$BOB" -- "$GRANT_A"
apierr g-bobrevoke 404 not_found
opj g-bad revoke --cookie="$ALICE" --if-match '' -- "$GRANT_A"
apierr g-bad 428 precondition_required
# A code taken before its grant is revoked: check 7 refuses it.
opj g-code flow --cookie="$ALICE" --client-id app-a --redirect-uri "$LOOP" --no-exchange
CODE_G=$(code_of g-code)
VER_G=$(jqr g-code .verifier)
[[ -n $CODE_G ]] || fail "g-code: no code: $(head -c 400 "$W/g-code.json")"
mark
opj g-revoke revoke --cookie="$ALICE" -- "$GRANT_A"
jqe g-revoke '.status == 204'
since_has 'consent revoked' 'client_id="?app-a' 'reason="?user' || fail "no 'consent revoked' line for app-a"
audit_has consent.revoked "^$AU\$" "^$GRANT_A\$" ".client == \"$A\" and .client_id == \"app-a\" and .reason == \"user\""
opj g-after grants --cookie="$ALICE"
jqe g-after '[.body.items[].client_id] == ["app-b"]'
opj g-oldrefresh refresh --client-id app-a --refresh-token="$REFRESH_A"
oerr g-oldrefresh 400 invalid_grant
mark
tokreq g-late --form grant_type=authorization_code --form "code=$CODE_G" --form "redirect_uri=$LOOP" \
  --form "code_verifier=$VER_G" --form client_id=app-a --form "resource=$RES"
oerr g-late 400 invalid_grant
refused token code grant
echo "ok: the grants API and revocation"
