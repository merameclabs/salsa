#!/usr/bin/env bash
# Gate 19: hosted clients on /mcp, in login mode with the test IdP and sshd,
# two registered clients, alice (ops), bob (lab) and a service principal ci (ops).
# - A client token drives server/discover, tools/list, session_open, shell_run and session_close
#   on dev-ssh; lab-ssh is not_found; sudo_secret_ref is forbidden.
# - (session_close: app-b's session, opened with the same open_key as app-a's.)
# - `agent session open` names mc-…/for:u-…; the sshd's certificate carries
#   agent:mc-…/for:u-…/s:s-…; alice's recordings list has the session as `App A for alice@…`, and
#   bob's doesn't.
# - Cross-actor denial: app-a's handle for alice is session_expired for app-b for alice, for app-a
#   for bob and for ci, and ci's session list doesn't show it; the same open_key from app-b opens
#   another session.
# - Bearer refusals with their reasons: a changed token (signature), a service principal's DPoP
#   token as Bearer (signature); a client token with the DPoP scheme fails gate 13's check, and at
#   /api/v1 it is gate 13's scheme refusal.
# - Revoking app-a's grant refuses its token (grant) and closes its session; `salsa client remove
#   app-b` refuses app-b's token.
set -euo pipefail
source "$REPO_ROOT/checks/19-mcp-authorization-server/lib.sh"
trap cleanup19 EXIT

oauth_env
URL=$PUBLIC
client_add app-a --redirect-uri https://app-a.example/cb --display-name "App A"
A=$MC
client_add app-b --redirect-uri https://app-b.example/cb --display-name "App B"
principal ci ops
AF=$W/ci.json
cookie_of alice@example.test
ALICE=$COOKIE
cookie_of bob@example.test
BOB=$COOKIE
AU=$(user_id alice@example.test)
CA_ID="$A/for:$AU"
BT="Bearer error=\"invalid_token\", resource_metadata=\"$PRM\""

flow fa "$ALICE" app-a https://app-a.example/cb
TA=$TOKEN
flow fb "$ALICE" app-b https://app-b.example/cb
TB=$TOKEN
flow fab "$BOB" app-a https://app-a.example/cb
TAB=$TOKEN
[[ -n $TA && -n $TB && -n $TAB ]] || fail "a flow gave no token: $(head -c 300 "$W/fa.json")"

ok_tool() { # NAME: a tool result that isn't an error
  jqe "$1" '.status == 200 and .is_error == false'
}
err_tool() { # NAME CODE
  jqe "$1" '.status == 200 and .is_error == true and .sc.code == $c' --arg c "$2"
}

# The tools, as app-a for alice.
opj m-disc mcp --token "$TA" server/discover
jqe m-disc '.status == 200 and (.body.result.supportedVersions | index("2026-07-28"))'
opj m-list mcp --token "$TA" tools/list
jqe m-list '.status == 200 and (.body.result.tools | map(.name) | index("shell_run"))'
mark
opj m-open tool --token "$TA" session_open '{"target": "dev-ssh", "open_key": "k1"}'
ok_tool m-open
HA=$(jqr m-open .sc.handle)
[[ $HA =~ ^sh-[0-9a-f]{24}$ ]] || fail "session_open gave the handle '$HA'"
since_has 'agent session open' "handle=\"?$HA" "principal=\"?$CA_ID" ||
  fail "no 'agent session open' line with handle $HA and principal $CA_ID"
SID=$(loglines 'agent session open' | jq -r --arg h "$HA" 'select(.handle == $h) | .session' | tail -n 1)
[[ $SID =~ ^s-[0-9a-f]{24}$ ]] || fail "no session id for $HA in the log"
MARKER=M$RANDOM$RANDOM
opj m-run tool --token "$TA" shell_run "{\"handle\": \"$HA\", \"cmd\": \"echo $MARKER\"}"
ok_tool m-run
jqe m-run '.sc.exit_code == 0 and (.sc.head | contains($m))' --arg m "$MARKER"
opj m-lab tool --token "$TA" session_open '{"target": "lab-ssh", "open_key": "k2"}'
err_tool m-lab not_found
opj m-sudo tool --token "$TA" shell_run "{\"handle\": \"$HA\", \"cmd\": \"true\", \"sudo\": true, \"sudo_secret_ref\": \"dev-sudo\"}"
err_tool m-sudo forbidden
jqe m-sudo '.sc.message | contains("hosted MCP clients")'
echo "ok: a client token drives the tools, within its user's targets and the cap"

# The certificate's key ID names the client and the user.
certs_of "$SSHD_AUTH_LOG" "$W/certs"
[[ -s $W/certs ]] || fail "the sshd recorded no certificate"
cert_info "$(tail -n 1 "$W/certs")" >"$W/cert.json"
jq -e --arg p "agent:$CA_ID/s:$SID" '.key_id == $p' "$W/cert.json" >/dev/null ||
  fail "the certificate's key ID is $(jq -c .key_id "$W/cert.json"), want agent:$CA_ID/s:$SID"
echo "ok: the key ID agent:$CA_ID/s:$SID"

# Cross-actor denial, and open_key per principal.
opj x-b tool --token "$TB" shell_run "{\"handle\": \"$HA\", \"cmd\": \"true\"}"
err_tool x-b session_expired
opj x-bob tool --token "$TAB" shell_run "{\"handle\": \"$HA\", \"cmd\": \"true\"}"
err_tool x-bob session_expired
rest x-ci POST "/sessions/$HA/jobs" '{"cmd": "true"}'
[[ $HTTP_STATUS == 410 ]] || fail "ci driving app-a's handle answered $HTTP_STATUS, want 410: $(head -c 300 "$W/x-ci.body")"
api_error x-ci session_expired
rest x-cilist GET /sessions
[[ $HTTP_STATUS == 200 ]] && jq -e '.sessions == []' "$W/x-cilist.body" >/dev/null ||
  fail "ci's GET /sessions: HTTP $HTTP_STATUS $(head -c 300 "$W/x-cilist.body")"
opj x-bopen tool --token "$TB" session_open '{"target": "dev-ssh", "open_key": "k1"}'
ok_tool x-bopen
HB=$(jqr x-bopen .sc.handle)
[[ $HB != "$HA" ]] || fail "app-b's open_key k1 reused app-a's session"
opj x-bclose tool --token "$TB" session_close "{\"handle\": \"$HB\"}"
ok_tool x-bclose
opj x-bgone tool --token "$TB" shell_run "{\"handle\": \"$HB\", \"cmd\": \"true\"}"
err_tool x-bgone session_expired
echo "ok: another actor's handle is as if it didn't exist"

# alice's recordings list the session, as app-a's; bob's don't.
recs() { # NAME COOKIE
  : >"$W/$1.hdr"
  HTTP_STATUS=$(curl -sS -k -o "$W/$1.json" -w '%{http_code}' -H 'Sec-Fetch-Site: same-origin' \
    -b "__Host-salsa_session=$2" "$PUBLIC/api/v1/recordings") || fail "recording_list failed"
}
recs rec-alice "$ALICE"
[[ $HTTP_STATUS == 200 ]] || fail "alice's recording_list answered $HTTP_STATUS"
jqe rec-alice 'any(.items[]; .id == $s and .kind == "agent" and .principal == $p and .who == "App A for alice@example.test")' \
  --arg s "$SID" --arg p "$CA_ID"
recs rec-bob "$BOB"
jqe rec-bob 'all(.items[]; .id != $s)' --arg s "$SID"
echo "ok: the recordings list"

# Bearer refusals.
CHANGED=$(python3 -I -c 'import sys; t = sys.argv[1]; print(t[:40] + ("B" if t[40] == "A" else "A") + t[41:])' "$TA")
mark
opj b-changed mcp --token "$CHANGED" server/discover
jqe b-changed '.status == 401 and .www == [$bt]' --arg bt "$BT"
refused request token signature
hdrs ci-h "$AF" POST "$RES"
SP_TOKEN=$TOKEN
mark
opj b-sp mcp --token "$SP_TOKEN" server/discover
jqe b-sp '.status == 401 and .www == [$bt]' --arg bt "$BT"
refused request token signature
opj b-dpop mcp --scheme DPoP --token "$TA" server/discover
jqe b-dpop '.status == 401 and .www == ["DPoP error=\"invalid_token\", algs=\"ES256\""]'
: >"$W/b-api.hdr"
st=$(curl -sS -k -o "$W/b-api.body" -D "$W/b-api.hdr" -w '%{http_code}' -H "Authorization: Bearer $TA" "$PUBLIC/api/v1/sessions")
[[ $st == 401 ]] && grep -qi '^www-authenticate: DPoP algs="ES256"' "$W/b-api.hdr" ||
  fail "a client token at /api/v1: HTTP $st, $(grep -i '^www-authenticate' "$W/b-api.hdr")"
echo "ok: Bearer refusals"

# Revoking app-a's grant: its token is refused, and its session closed.
opj c-fa claims "$TA"
GA=$(jqr c-fa .grant)
opj rv revoke --cookie="$ALICE" -- "$GA"
jqe rv '.status == 204'
mark
opj after-rv mcp --token "$TA" server/discover
jqe after-rv '.status == 401 and .www == [$bt]' --arg bt "$BT"
refused request token grant
audit_has session.closed "^$CA_ID\$" "^$SID\$" '.kind == "agent" and .reason == "closed"'
flow fa2 "$ALICE" app-a https://app-a.example/cb
opj x-after tool --token "$TOKEN" shell_run "{\"handle\": \"$HA\", \"cmd\": \"true\"}"
err_tool x-after session_expired
echo "ok: revoking ends the grant's token and its session"

# salsa client remove: app-b's token is refused at its next request.
opj pre-rm mcp --token "$TB" server/discover
jqe pre-rm '.status == 200'
tcli rm-b client remove app-b
want_rc rm-b 0
grep -qxF 'removed client app-b (1 grants revoked)' "$W/rm-b.out" || fail "salsa client remove app-b printed '$(cat "$W/rm-b.out")'"
mark
opj post-rm mcp --token "$TB" server/discover
jqe post-rm '.status == 401 and .www == [$bt]' --arg bt "$BT"
refused request token grant
echo "ok: a removed client's token is refused"
