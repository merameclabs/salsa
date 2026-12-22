#!/usr/bin/env bash
# Gate 19: secrets stay secret, at RUST_LOG=debug.
# - A run of the flows (consent, codes, a failed PKCE, the token and refresh grants, an unknown
#   refresh token, an MCP call) collects every code, verifier, state, client token and refresh
#   token it saw.
# - None of them is in the server's log or anywhere in the state directory (salsa.db included).
# - The refresh tokens are stored only as 32-byte SHA-256 hashes: the newest one's hash is in
#   oauth_refresh_tokens, and no row holds a token's text.
set -euo pipefail
source "$REPO_ROOT/checks/19-mcp-authorization-server/lib.sh"
trap cleanup19 EXIT

export RUST_LOG=debug
oauth_env
client_add app-h --redirect-uri https://app-h.example/cb --redirect-uri http://127.0.0.1/callback
cookie_of alice@example.test
ALICE=$COOKIE
: >"$W/secrets.txt"
keep() { # NAME: the codes, verifiers, states and tokens of a flow's JSON
  jq -r '.verifier, .state, (.params.code // [] | .[]), (.token.body.access_token? // empty),
    (.token.body.refresh_token? // empty)' "$W/$1.json" | grep -v -e '^null$' -e '^$' >>"$W/secrets.txt" || true
}

flow h1 "$ALICE" app-h https://app-h.example/cb
keep h1
grep -q 'DEBUG' "$LOG_FILE" || fail "RUST_LOG=debug wasn't applied: no DEBUG line in the log"
flow h2 "$ALICE" app-h http://127.0.0.1:9999/callback
keep h2
flow h3 "$ALICE" app-h https://app-h.example/cb --token-param code_verifier=wrongwrongwrongwrongwrongwrongwrongwrongwrong
keep h3
R1=$REFRESH
[[ -z $R1 ]] || fail "a wrong verifier got a refresh token"
flow h4 "$ALICE" app-h https://app-h.example/cb
keep h4
R1=$REFRESH
opj h5 refresh --client-id app-h --refresh-token="$R1"
jq -r '.body.access_token, .body.refresh_token' "$W/h5.json" >>"$W/secrets.txt"
R2=$(jqr h5 .body.refresh_token)
T2=$(jqr h5 .body.access_token)
opj h6 mcp --token "$T2" server/discover
jqe h6 '.status == 200'
opj h7 refresh --client-id app-h --refresh-token AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA
jqe h7 '.status == 400'
[[ $(wc -l <"$W/secrets.txt") -ge 10 ]] || fail "too few secrets were collected: $(wc -l <"$W/secrets.txt")"
sleep 1

if grep -rlF -f "$W/secrets.txt" "$LOG_FILE" "$STATE" 2>/dev/null; then
  fail "a code, a verifier, a state or a token is in the files above"
fi
python3 -I - "$STATE/salsa.db" "$R2" <<'PY'
import hashlib
import sqlite3
import sys

db, r2 = sys.argv[1], sys.argv[2]
c = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
rows = c.execute("SELECT token_sha256 FROM oauth_refresh_tokens").fetchall()
if not rows or not all(isinstance(r[0], bytes) and len(r[0]) == 32 for r in rows):
    sys.exit(f"FAIL: oauth_refresh_tokens' hashes aren't 32-byte blobs: {rows[:3]}")
if hashlib.sha256(r2.encode()).digest() not in {r[0] for r in rows}:
    sys.exit("FAIL: the newest refresh token's SHA-256 isn't in oauth_refresh_tokens")
PY
echo "ok: $(wc -l <"$W/secrets.txt") codes, verifiers, states and tokens kept out of the log and the state directory"
