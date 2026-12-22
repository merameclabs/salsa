#!/usr/bin/env bash
# Gate 19: discovery and /mcp's challenges.
# - Login mode: the protected resource metadata and the authorization server metadata, exactly;
#   no root PRM.
# - /mcp's 401s in login mode:
#   - no token, another scheme, or two Authorization headers: two challenges, Bearer (with
#     resource_metadata and scope) first, then DPoP;
#   - a bad Bearer token: one Bearer invalid_token challenge, logged with its reason;
#   - a bad DPoP token: gate 13's refusal.
# - [oauth] cimd = false shows in the metadata; an unknown [oauth] key is refused at start.
# - --dev: no discovery or /oauth/authorize (404), /mcp's 401 as before, the authorization_code
#   grant unsupported, and [oauth] refused at start.
set -euo pipefail
source "$REPO_ROOT/checks/19-mcp-authorization-server/lib.sh"
trap cleanup19 EXIT

get() { # NAME PATH: GET ${BASE:-$PUBLIC}PATH; the body in $W/NAME.body, the headers in $W/NAME.hdr
  : >"$W/$1.hdr"
  HTTP_STATUS=$(curl -sS -k -o "$W/$1.body" -D "$W/$1.hdr" -w '%{http_code}' "${BASE:-$PUBLIC}$2") ||
    fail "GET $2 failed"
}
ctype() { grep -i '^content-type:' "$W/$1.hdr" | head -n 1 | cut -d: -f2- | sed 's/^ *//' | tr -d '\r'; }

oauth_env
B0="Bearer resource_metadata=\"$PRM\", scope=\"mcp\""
BT="Bearer error=\"invalid_token\", resource_metadata=\"$PRM\""
D0='DPoP algs="ES256"'
DT='DPoP error="invalid_token", algs="ES256"'

# The protected resource metadata, at the MCP endpoint's path only.
get prm /.well-known/oauth-protected-resource/mcp
[[ $HTTP_STATUS == 200 ]] || fail "the PRM answered $HTTP_STATUS: $(head -c 300 "$W/prm.body")"
[[ $(ctype prm) == application/json* ]] || fail "the PRM's Content-Type is '$(ctype prm)'"
jq -e --arg r "$RES" --arg i "$PUBLIC" '. == {"resource": $r, "authorization_servers": [$i],
    "scopes_supported": ["mcp"], "bearer_methods_supported": ["header"]}' "$W/prm.body" >/dev/null ||
  fail "the PRM is $(head -c 400 "$W/prm.body")"
get rootprm /.well-known/oauth-protected-resource
[[ $HTTP_STATUS == 404 ]] || fail "a root PRM answered $HTTP_STATUS, want 404"
echo "ok: the protected resource metadata"

# The authorization server metadata: exactly these members, in this order.
get asm /.well-known/oauth-authorization-server
[[ $HTTP_STATUS == 200 ]] || fail "the metadata answered $HTTP_STATUS: $(head -c 300 "$W/asm.body")"
[[ $(ctype asm) == application/json* ]] || fail "the metadata's Content-Type is '$(ctype asm)'"
jq -e --arg i "$PUBLIC" '[keys_unsorted[]] == ["issuer", "authorization_endpoint", "token_endpoint",
      "response_types_supported", "grant_types_supported", "code_challenge_methods_supported",
      "token_endpoint_auth_methods_supported", "scopes_supported", "client_id_metadata_document_supported",
      "authorization_response_iss_parameter_supported"]
    and .issuer == $i and .authorization_endpoint == ($i + "/oauth/authorize")
    and .token_endpoint == ($i + "/oauth/token") and .response_types_supported == ["code"]
    and .grant_types_supported == ["authorization_code", "refresh_token"]
    and .code_challenge_methods_supported == ["S256"] and .token_endpoint_auth_methods_supported == ["none"]
    and .scopes_supported == ["mcp", "offline_access"] and .client_id_metadata_document_supported == true
    and .authorization_response_iss_parameter_supported == true' "$W/asm.body" >/dev/null ||
  fail "the authorization server metadata is $(head -c 900 "$W/asm.body")"
echo "ok: the authorization server metadata"

# /mcp's 401s.
mark
opj m-none mcp --no-auth server/discover
jqe m-none '.status == 401 and .www == [$b0, $d0] and .body.jsonrpc == "2.0" and .body.error.code == -32600
  and (.body | has("id") | not)' --arg b0 "$B0" --arg d0 "$D0"
refused request token missing
mark
opj m-basic mcp --scheme Basic --token dXNlcjpwYXNz server/discover
jqe m-basic '.status == 401 and .www == [$b0, $d0]' --arg b0 "$B0" --arg d0 "$D0"
refused request token scheme
mark
opj m-garbage mcp --token garbage server/discover
jqe m-garbage '.status == 401 and .www == [$bt] and .body.error.code == -32600' --arg bt "$BT"
refused request token malformed
opj m-dpop mcp --scheme DPoP --token garbage server/discover
jqe m-dpop '.status == 401 and .www == [$dt]' --arg dt "$DT"
# Two Authorization headers: as if there were none.
: >"$W/two.hdr"
st=$(curl -sS -k -o "$W/two.body" -D "$W/two.hdr" -w '%{http_code}' -X POST "$RES" \
  -H 'Authorization: Bearer a' -H 'Authorization: Bearer b' -H 'Content-Type: application/json' \
  -H 'Accept: application/json, text/event-stream' -H 'MCP-Protocol-Version: 2026-07-28' \
  -H 'Mcp-Method: server/discover' --data-binary '{"jsonrpc":"2.0","id":1,"method":"server/discover","params":{}}')
www=$(grep -i '^www-authenticate:' "$W/two.hdr" | cut -d: -f2- | sed 's/^ *//' | tr -d '\r' | paste -sd'|')
[[ $st == 401 && $www == "$B0|$D0" ]] || fail "two Authorization headers: HTTP $st, WWW-Authenticate '$www'"
echo "ok: /mcp's 401 challenges in login mode"

# [oauth] cimd = false, and an unknown key.
oauth_restart "$(printf '[oauth]\ncimd = false')"
get asm2 /.well-known/oauth-authorization-server
jq -e '.client_id_metadata_document_supported == false' "$W/asm2.body" >/dev/null ||
  fail "with [oauth] cimd = false the metadata says $(jq -c .client_id_metadata_document_supported "$W/asm2.body")"
salsa_stop || fail "salsa serve didn't stop cleanly"
login_config "$W/bad.toml" "$(printf '[oauth]\nlogos = true')"
serve_rc badkey --listen 127.0.0.1:0 --public-url "$PUBLIC" --config "$W/bad.toml"
want_err badkey 1 logos
echo "ok: [oauth] cimd = false, and an unknown key refused"

# --dev: none of it.
STATE=$W/dev
: >"$W/empty.toml"
dev_start "$W/empty.toml"
BASE=$SALSA_URL
for p in /.well-known/oauth-protected-resource/mcp /.well-known/oauth-authorization-server \
  "/oauth/authorize?response_type=code&client_id=x&redirect_uri=https%3A%2F%2Fexample.com%2Fcb"; do
  get dev404 "$p"
  [[ $HTTP_STATUS == 404 ]] || fail "--dev: GET $p answered $HTTP_STATUS, want 404"
done
: >"$W/devmcp.hdr"
st=$(curl -sS -k -o "$W/devmcp.body" -D "$W/devmcp.hdr" -w '%{http_code}' -X POST "$BASE/mcp" \
  -H 'Content-Type: application/json' -H 'Accept: application/json, text/event-stream' \
  -H 'MCP-Protocol-Version: 2026-07-28' -H 'Mcp-Method: server/discover' \
  --data-binary '{"jsonrpc":"2.0","id":1,"method":"server/discover","params":{}}')
www=$(grep -i '^www-authenticate:' "$W/devmcp.hdr" | cut -d: -f2- | sed 's/^ *//' | tr -d '\r' | paste -sd'|')
[[ $st == 401 && $www == "$D0" ]] || fail "--dev: /mcp without a token: HTTP $st, WWW-Authenticate '$www', want '$D0' alone"
st=$(curl -sS -k -o "$W/devtok.body" -w '%{http_code}' -X POST "$BASE/oauth/token" \
  --data 'grant_type=authorization_code&code=x&redirect_uri=https%3A%2F%2Fexample.com%2Fcb&code_verifier=x&client_id=x')
[[ $st == 400 ]] && jq -e '.error == "unsupported_grant_type"' "$W/devtok.body" >/dev/null ||
  fail "--dev: the authorization_code grant answered $st $(head -c 300 "$W/devtok.body")"
salsa_stop || fail "salsa serve --dev didn't stop cleanly"
printf '[oauth]\ncimd = true\n' >"$W/devoauth.toml"
RC=0
timeout 10 "$SALSA_BIN" serve --dev --listen 127.0.0.1:0 --state-dir "$W/dev2" --web-root "$REPO_ROOT/web/dist" \
  --config "$W/devoauth.toml" >"$W/devoauth.out" 2>"$W/devoauth.err" </dev/null || RC=$?
if grep -q '"event":"listening"' "$W/devoauth.out"; then fail "--dev started with an [oauth] table"; fi
[[ $RC == 1 ]] && grep -qF -- '--dev has no authorization server: remove [oauth]' "$W/devoauth.err" ||
  fail "--dev with [oauth]: exit $RC, stderr $(tail -c 400 "$W/devoauth.err")"
echo "ok: --dev has no authorization server"
