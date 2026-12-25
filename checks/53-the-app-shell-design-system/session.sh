#!/usr/bin/env bash
# Gate 53: the session scheme and the launch's hand-off, black-box, with curl as a browser sends
# its requests.
# - Login mode (gate 10's server: alice has ops, dev-ssh; bob lab, lab-ssh): alice's cookie from a
#   same-origin page (or a typed URL, for a GET) reaches me, target_list, target_get and
#   launch_create as her; a missing or cross-site Sec-Fetch-Site is 403, no cookie 401, each as
#   problem details; the cookie reaches no agent operation (401, the envelope); an Authorization
#   header never falls back to it; a launch and its redeem (no cookie: the code is the credential)
#   give a ticket bound to the browser's key, with its URL, that opens dev-ssh over SWP; a code
#   redeemed twice is 401; the log holds neither.
# - --dev: no credentials is the dev user for the session operations, and 401 for an agent one; a
#   foreign Origin is 403; the dev principal by DPoP is me's `dpop`.
set -euo pipefail
C52=$REPO_ROOT/checks/52-embeddable-viewer-the-client-library
source "$C52/lib.sh"
trap login_cleanup EXIT
JWK=$(python3 -I "$C52/jwk.py" "$K1")
SO=(-H 'Sec-Fetch-Site: same-origin')
JSONH=(-H 'Content-Type: application/json')

problem() { # STATUS CODE: the last response is RFC 9457 problem details with STATUS and CODE
  [[ $HTTP_STATUS == "$1" ]] || fail "$LAST answered $HTTP_STATUS, want $1: $(head -c 300 "$RESP")"
  [[ $(header content-type) == application/problem+json* ]] ||
    fail "$LAST: Content-Type '$(header content-type)', want application/problem+json"
  jq -e --arg c "$2" --argjson s "$1" '(keys | sort) == ["code", "detail", "errors", "retryable", "status", "title", "type"]
    and .type == "about:blank" and .status == $s and .code == $c and (.title | type == "string" and length > 0)
    and (.detail | type == "string" and length > 0)
    and (if $c == "invalid_request" then (.errors | type == "array" and length > 0) else .errors == null end)' \
    "$RESP" >/dev/null || fail "$LAST: not a $1 $2 problem: $(head -c 400 "$RESP")"
}
ok_json() { # the last response is 200 with JSON
  [[ $HTTP_STATUS == 200 ]] || fail "$LAST answered $HTTP_STATUS, want 200: $(head -c 300 "$RESP")"
  [[ $(header content-type) == application/json* ]] || fail "$LAST: Content-Type '$(header content-type)'"
}
jqr() { # FILTER WHAT: fails unless jq -e FILTER holds on the last body
  jq -e "$1" "$RESP" >/dev/null 2>&1 || fail "$2: $(head -c 500 "$RESP")"
}
redeem_body() { # CODE
  jq -cn --arg c "$1" --argjson j "$JWK" '{code: $c, jwk: $j}'
}

# 1. Login mode.
login_env
sign_in "$W/alice.jar" alice@example.test
A=(-b "$W/alice.jar")
req GET /api/v1/me "${A[@]}" "${SO[@]}"
ok_json
# me says whether the caller is an admin (this server names no [admin] roles), and whether they
# read every recording (me.auditor), which alice doesn't.
jqr '(keys | sort) == ["admin", "auditor", "email", "expires_at", "id", "kind", "method", "name", "roles", "sysadmin"]
  and (.id | startswith("u-"))
  and .kind == "user" and .email == "alice@example.test" and .roles == ["ops"] and .method == "oidc"
  and (.expires_at | type == "string") and .admin == false and .auditor == false and .sysadmin == false' "me as alice"
ALICE=$(jq -r .id "$RESP")
req GET /api/v1/me "${A[@]}" -H 'Sec-Fetch-Site: none'
ok_json
req GET /api/v1/me "${A[@]}"
problem 403 forbidden
req GET /api/v1/me "${A[@]}" -H 'Sec-Fetch-Site: cross-site'
problem 403 forbidden
req GET /api/v1/me "${SO[@]}"
problem 401 unauthenticated
req GET /api/v1/targets "${A[@]}" "${SO[@]}"
ok_json
jqr '. == {"items": [{"name": "dev-ssh", "kind": "ssh", "host": "127.0.0.1", "group": null}], "next_cursor": null}' "alice's targets"
req GET /api/v1/targets/dev-ssh "${A[@]}" "${SO[@]}"
ok_json
jqr '. == {"name": "dev-ssh", "kind": "ssh", "files": "both"}' "target_get dev-ssh as alice"
for t in lab-ssh no-such-target; do
  req GET "/api/v1/targets/$t" "${A[@]}" "${SO[@]}"
  problem 404 not_found
done
echo "ok: alice's session reaches me, target_list and target_get, from a same-origin page alone"

# The cookie reaches no agent operation, and an Authorization header is never the cookie's.
req GET /api/v1/sessions "${A[@]}" "${SO[@]}"
[[ $HTTP_STATUS == 401 ]] || fail "GET /api/v1/sessions with alice's cookie answered $HTTP_STATUS, want 401"
envelope unauthenticated
req POST /api/v1/launches "${A[@]}" "${SO[@]}" "${JSONH[@]}" -H 'Authorization: DPoP x' -d '{"target": "dev-ssh"}'
problem 401 unauthenticated
req GET /api/v1/me "${A[@]}" "${SO[@]}" -H 'Authorization: Bearer x'
problem 401 unauthenticated
req POST /api/v1/launches "${A[@]}" -H 'Sec-Fetch-Site: none' "${JSONH[@]}" -d '{"target": "dev-ssh"}'
problem 403 forbidden
req POST /api/v1/launches "${A[@]}" "${SO[@]}" "${JSONH[@]}" -d '{"target": "lab-ssh"}'
problem 404 not_found
req POST /api/v1/launches "${A[@]}" "${SO[@]}" "${JSONH[@]}" -d '{"target": "dev-ssh", "join": "s-x"}'
problem 400 invalid_request

# A launch, its redeem and the ticket over SWP.
req POST /api/v1/launches "${A[@]}" "${SO[@]}" "${JSONH[@]}" -d '{"target": "dev-ssh"}'
ok_json
jqr '(keys | sort) == ["code", "expires_at", "ticket"] and (.code | type == "string" and length > 0) and .ticket == null' "launch_create"
CODE=$(jq -r .code "$RESP")
req POST /api/v1/tickets -H 'Sec-Fetch-Site: cross-site' "${JSONH[@]}" -d "$(redeem_body "$CODE")"
problem 403 forbidden
req POST /api/v1/tickets "${SO[@]}" "${JSONH[@]}" \
  -d "$(jq -cn --arg c "$CODE" '{code: $c, jwk: {kty: "EC", crv: "P-384", x: "AA", y: "AA"}}')"
problem 400 invalid_request
req POST /api/v1/tickets "${SO[@]}" "${JSONH[@]}" -d "$(redeem_body "$CODE")"
ok_json
jq -e --arg u "wss://localhost:$PORT/swp" '(keys | sort) == ["edge", "expires_at", "fallback_url", "ticket", "url", "webtransport"]
  and .url == $u and (.edge | startswith("e-")) and (.ticket | startswith("v4.public."))
  and (.webtransport == null or (.webtransport.certificate_hashes | all(test("^[0-9a-f]{64}$"))))' "$RESP" >/dev/null ||
  fail "ticket_redeem's answer: $(head -c 500 "$RESP")"
TICKET=$(jq -r .ticket "$RESP")
EDGE=$(jq -r .edge "$RESP")
eclaims | jq -e --arg u "$ALICE" --argjson j "$JWK" \
  '.sub == $u and .act == "open" and .target == "dev-ssh" and .cnf.jwk == $j and (has("embed") | not)' >/dev/null ||
  fail "the redeemed ticket's claims: $(eclaims)"
WSS=$SWP
econnect app-open "$K1" "$PUBLIC" --attach open:dev-ssh
ejqf app-open '.welcome == true and .attach[0].result == "opened" and .attach[0].role == "controller"'
req POST /api/v1/tickets "${SO[@]}" "${JSONH[@]}" -d "$(redeem_body "$CODE")"
problem 401 unauthenticated
! grep -qF -- "$CODE" "$LOG_FILE" || fail "salsa serve's log has a launch code"
! grep -qF -- "${TICKET#v4.public.}" "$LOG_FILE" || fail "salsa serve's log has a ticket"
echo "ok: a launch and its redeem hand alice a ticket for her key, which opens dev-ssh, once"
salsa_stop || fail "login mode didn't stop cleanly"
idp_stop

# 2. --dev's browser.
STATE=$W/dev-state
write_config "$W/dev.toml" "$SSHD_HOSTKEY"
dev_start "$W/dev.toml"
BASE=$SALSA_URL
req GET /api/v1/me
ok_json
# --dev's browser is an admin, and reads every recording.
jqr '. == {"id": "dev", "kind": "dev", "name": "dev", "email": null, "roles": [], "method": "dev", "expires_at": null,
  "admin": true, "auditor": true, "sysadmin": false}' "me as --dev's browser"
req GET /api/v1/me -H 'Origin: https://evil.example'
problem 403 forbidden
req GET /api/v1/sessions
[[ $HTTP_STATUS == 401 ]] || fail "--dev: GET /api/v1/sessions with no credentials answered $HTTP_STATUS, want 401"
envelope unauthenticated
mapfile -t dpop < <("$DEV" agent headers --agent-file "$STATE/dev-agent.json" --method GET --url "$SALSA_URL/api/v1/me")
hdrs=()
for h in "${dpop[@]}"; do hdrs+=(-H "$h"); done
req GET /api/v1/me "${hdrs[@]}"
ok_json
jqr '.id == "dev" and .kind == "dev" and .method == "dpop"' "me as the dev principal by DPoP"
req GET /api/v1/targets
ok_json
jqr 'any(.items[]; . == {"name": "dev-ssh", "kind": "ssh", "host": "127.0.0.1", "group": null})' "--dev's targets"
req POST /api/v1/launches "${JSONH[@]}" -d '{"target": "dev-ssh"}'
ok_json
CODE=$(jq -r .code "$RESP")
req POST /api/v1/tickets "${JSONH[@]}" -d "$(redeem_body "$CODE")"
ok_json
jq -e --arg u "wss://${SALSA_URL#https://}/swp" '.url == $u' "$RESP" >/dev/null ||
  fail "--dev's redeem: want url wss://${SALSA_URL#https://}/swp, got $(head -c 300 "$RESP")"
echo "ok: --dev's browser is the dev user for the session operations alone"
