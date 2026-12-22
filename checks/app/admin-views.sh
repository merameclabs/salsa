#!/usr/bin/env bash
# Agents' access for admins through /api/v1/admin/, black-box in login mode with the test IdP and
# sshd (gate 20's set-up: alice on dev-ssh and lab-ssh, bob on lab-ssh), carol an admin. The
# configuration holds a secret in each place it has one: [oidc]'s client secret (the IdP's file),
# [tls]'s key (a copy of the server's own), and a webhook witness's URL's userinfo, path, query and
# fragment.
# - The settings (admin_settings_get): [limits] with its value, default and range, the rest of the
#   configuration, and none of those secrets anywhere in the answer; 403 to alice.
# - Hosted clients: carol pre-registers gate-app (admin_client_put, If-None-Match: *); alice allows
#   it and its token works at /mcp; carol's list shows alice's grant and its agent, which carol
#   kills (its next call agent_killed) and lifts; carol removes the client by its tag
#   (admin_client_delete), and its token is refused at its next call.
# - Every person's connector tokens: alice's token listed for carol with alice's email, never the
#   token; carol revokes it by its tag (admin_connector_token_revoke), and it is refused at /mcp.
# - Each change audited as carol. (56.admin.refused reads every /admin/ operation from the
#   contract, these six among them, and refuses them to a non-admin.)
set -euo pipefail
source "$REPO_ROOT/checks/20-connector-tokens-runs-and-jobs/lib.sh"
trap cleanup19 EXIT

# A secret in each place the configuration has one: the IdP's client secret ([oidc], login_config's),
# a webhook witness's URL's credentials, and, after a restart, [tls] serving a copy of the server's
# own certificate and key (so that the CA the helpers trust stays the one served).
WPASS=webhook-pass-$RANDOM$RANDOM
WQUERY=query-secret-$RANDOM$RANDOM
WFRAG=frag-secret-$RANDOM$RANDOM
WPATH=path-secret-$RANDOM$RANDOM
TOML=$(printf '[[witness]]\nname = "siem"\nkind = "webhook"\nurl = "https://anchors:%s@127.0.0.1:9/hooks/%s?token=%s#%s"\n\n[limits]\ncalls_per_minute = 900\n' \
  "$WPASS" "$WPATH" "$WQUERY" "$WFRAG")
conn_env "$TOML"
mkdir -p "$W/tls"
cp "$STATE/tls/cert.pem" "$W/tls/salsa.crt"
(umask 077 && cp "$STATE/tls/key.pem" "$W/tls/salsa.key")
chmod 600 "$W/tls/salsa.key"
CERT_KEY=$W/tls/salsa.key
oauth_restart "$(printf '%s\n\n[tls]\ncert_file = "%s"\nkey_file = "%s"\n' "$TOML" "$W/tls/salsa.crt" "$CERT_KEY")"
export AU

tcli grant-carol user grant carol@example.test admin
want_rc grant-carol 0
cookie_of carol@example.test
CAROL=$COOKIE
CU=$(user_id carol@example.test)

admin() { # COOKIE METHOD PATH [CURL ARGS...]: /api/v1/admin/PATH, same-origin
  local cookie=$1 m=$2 p=$3
  shift 3
  req "$m" "/api/v1/admin/$p" -H "Cookie: __Host-salsa_session=$cookie" -H 'Sec-Fetch-Site: same-origin' "$@"
}
me() { # COOKIE METHOD PATH [CURL ARGS...]: /api/v1/me/PATH, same-origin
  local cookie=$1 m=$2 p=$3
  shift 3
  req "$m" "/api/v1/me/$p" -H "Cookie: __Host-salsa_session=$cookie" -H 'Sec-Fetch-Site: same-origin' "$@"
}
want() { # STATUS [JQ FILTER WHAT]
  [[ $HTTP_STATUS == "$1" ]] || fail "$LAST answered $HTTP_STATUS, want $1: $(head -c 400 "$RESP")"
  [[ -z ${2:-} ]] || jq -e "$2" "$RESP" >/dev/null || fail "$LAST: $3: $(head -c 800 "$RESP")"
}
JSONH=(-H 'Content-Type: application/json')
enc() { jq -rn --arg s "$1" '$s | @uri'; }

# --- The settings: the budgets, the rest, and no secret -------------------------------------------------
admin "$ALICE" GET settings
want 403 '.code == "forbidden"' "alice isn't an admin"
admin "$CAROL" GET settings
want 200 '.mode == "login"' "the settings"
key() { jq -c --arg t "$1" --arg k "$2" '.sections[] | select(.table == $t) | .keys[] | select(.key == $k)' "$RESP"; }
[[ $(key limits calls_per_minute) == '{"key":"calls_per_minute","value":900,"default":1200,"min":1,"max":100000,"redacted":false}' ]] ||
  fail "[limits] calls_per_minute: $(key limits calls_per_minute)"
[[ $(key limits sessions | jq .value) == 40 ]] || fail "[limits] sessions: $(key limits sessions)"
[[ $(key oidc client_secret | jq -c '[.value, .redacted]') == '[null,true]' ]] ||
  fail "[oidc] client_secret isn't named without its value: $(key oidc client_secret)"
[[ $(key oidc client_id | jq -r .value) == "$IDP_CLIENT" ]] || fail "[oidc] client_id: $(key oidc client_id)"
[[ $(key tls key_file | jq -r .value) == "$CERT_KEY" ]] || fail "[tls] key_file isn't its path: $(key tls key_file)"
[[ $(key witness url | jq -c '[.value, .redacted]') == '["https://127.0.0.1:9/",true]' ]] ||
  fail "the webhook's URL isn't shown without its credentials: $(key witness url)"
SECRET=$(head -n 1 "$IDP_SECRET_FILE")
[[ -n $SECRET ]] || fail "the IdP's client secret file is empty"
KEYLINE=$(sed -n 2p "$CERT_KEY")
[[ ${#KEYLINE} -gt 20 ]] || fail "the TLS key's second line is '$KEYLINE'"
for s in "$SECRET" "$KEYLINE" "$WPASS" "$WPATH" "$WQUERY" "$WFRAG" "anchors:"; do
  if grep -qF -- "$s" "$RESP"; then fail "the settings show a secret ($s): $(head -c 400 "$RESP")"; fi
done
echo "ok: the settings show [limits] with its defaults and ranges, and none of the four secrets"

# --- A hosted client pre-registered, its person's agent killed and lifted, removed ---------------------
BODY='{"name": "Gate App", "redirect_uris": ["http://127.0.0.1/cb"]}'
admin "$ALICE" PUT clients/gate-app "${JSONH[@]}" -H 'If-None-Match: *' --data-binary "$BODY"
want 403
admin "$CAROL" PUT clients/gate-app "${JSONH[@]}" --data-binary "$BODY"
want 428
admin "$CAROL" PUT clients/gate-app "${JSONH[@]}" -H 'If-None-Match: *' --data-binary "$BODY"
want 201 '.client_id == "gate-app" and .kind == "registered" and .settings.name == "Gate App" and .grants == []' "pre-registered"
MCID=$(jq -r .id "$RESP")
flow f1 "$ALICE" gate-app http://127.0.0.1:9/cb
[[ -n $TOKEN ]] || fail "alice's consent gave no token: $(head -c 600 "$W/f1.json")"
APP_TOKEN=$TOKEN
opj a1 mcp --token "$APP_TOKEN" tools/list
jqe a1 '.status == 200'
admin "$CAROL" GET clients
want 200 'any(.items[]; .client_id == "gate-app" and (.grants | length) == 1
  and .grants[0].who == "alice@example.test" and .grants[0].agent == (.id + "/for:" + $ENV.AU))' "alice's grant listed"
GAGENT=$(jq -r '.items[] | select(.client_id == "gate-app") | .grants[0].agent' "$RESP")
CTAG=$(jq -r '.items[] | select(.client_id == "gate-app") | .etag' "$RESP")
admin "$CAROL" POST "agents/$(enc "$GAGENT")/kill"
want 200 '.kind == "client" and .by_who == "carol@example.test"' "alice's agent of gate-app killed"
opj a2 tool --token "$APP_TOKEN" session_open '{"target": "dev-ssh", "open_key": "admin-views-1"}'
err_tool a2 agent_killed
admin "$CAROL" GET clients
want 200 'any(.items[]; .client_id == "gate-app" and .grants[0].killed.liftable and .grants[0].killed.by_who == "carol@example.test")' "the kill listed"
admin "$CAROL" POST "agents/$(enc "$GAGENT")/lift"
want 204
opj a3 tool --token "$APP_TOKEN" session_open '{"target": "dev-ssh", "open_key": "admin-views-2"}'
ok_tool a3
admin "$CAROL" DELETE clients/gate-app -H 'If-Match: "0"'
want 412
admin "$CAROL" DELETE clients/gate-app -H "If-Match: $CTAG"
want 204
opj a4 mcp --token "$APP_TOKEN" tools/list
jqe a4 '.status == 401'
admin "$CAROL" GET clients
want 200 'all(.items[]; .client_id != "gate-app")' "gate-app gone"
me "$ALICE" GET apps
want 200 'all(.items[]; .client_id != "gate-app")' "alice's consent gone with it"
echo "ok: a client pre-registered and allowed; its person's agent killed and lifted; removed, its token refused at its next call"

# --- Every person's connector tokens: alice's listed and revoked by carol -------------------------------
me "$ALICE" POST connector-tokens "${JSONH[@]}" \
  --data-binary '{"name": "gate", "tools": ["shell_run"], "targets": ["dev-ssh"], "ttl_s": 3600}'
want 201
T=$(jq -r .token "$RESP")
TID=$(jq -r .id "$RESP")
export TID
printf '%s\n' "$T" >>"$W/tokens.txt"
opj t1 mcp --token "$T" tools/list
jqe t1 '.status == 200'
admin "$ALICE" GET connector-tokens
want 403
admin "$CAROL" GET connector-tokens
want 200 'any(.items[]; .id == $ENV.TID and .who == "alice@example.test" and .user == $ENV.AU and .killed == null)' "alice's token listed"
if grep -qF -- "$T" "$RESP"; then fail "the admin's token list holds the token"; fi
TTAG=$(jq -r '.items[] | select(.id == $ENV.TID) | .etag' "$RESP")
admin "$CAROL" DELETE "connector-tokens/$TID"
want 428
admin "$CAROL" DELETE "connector-tokens/$TID" -H "If-Match: $TTAG"
want 204
opj t2 mcp --token "$T" tools/list
jqe t2 '.status == 401'
admin "$CAROL" GET connector-tokens
want 200 'all(.items[]; .id != $ENV.TID)' "the token gone"
echo "ok: alice's connector token listed for carol, revoked by its tag, and refused at its next call"

# --- Audited as carol -----------------------------------------------------------------------------------
audit_has client.added "^$CU\$" "^$MCID\$" '.client_id == "gate-app"'
audit_has agent.killed "^$CU\$" "^$GAGENT\$" 'true'
audit_has agent.lifted "^$CU\$" "^$GAGENT\$" 'true'
audit_has client.removed "^$CU\$" "^$MCID\$" '.grants == 1'
audit_has connector_token.revoked "^$CU\$" "^$TID\$" 'true'
echo "ok: each change audited as carol"
