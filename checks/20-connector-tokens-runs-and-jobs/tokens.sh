#!/usr/bin/env bash
# Gate 20: connector tokens, in login mode with the test IdP and sshd, alice granted ops and lab
# (dev-ssh and lab-ssh), bob lab, at RUST_LOG=debug.
# - Minting: each refusal stores nothing; the answer exactly; alice's list and bob's empty one; the
#   audit entry, and the log line without the token.
# - The matrix at /mcp, with `nightly` for shell_run and fs_read on dev-ssh: tools/list exactly;
#   shell_run and fs_read work; fs_write, shell_write and wait_event are forbidden, before their
#   arguments; lab-ssh is not_found; sudo_secret_ref is forbidden; on_behalf_of is invalid_request.
# - The principal ct-…/for:u-… in `agent session open` and in the certificate's key ID; alice's
#   recordings list the session as `nightly for alice@example.test`, and bob's don't.
# - Refusals with their logged reasons: malformed, unknown, expired and audience (the last two by
#   changing a row in the store); an expired token isn't listed; the token at /api/v1.
# - A restart on the same state: the token still works.
# - Revoking: bob's 404, no If-Match's 428 and another tag's 412, then 204 by its tag;
#   `connector token revoked`; the audit's
#   connector_token.revoked and its open session's session.closed; the token refused (unknown).
# - With 50 unexpired tokens, the next mint is refused.
# - No token is in the server's log or the state directory, and a token's row holds its SHA-256.
# - The tokens are the contract's connector_token_list, _create and _revoke (the old page's three
#   /api/oauth/connector-tokens routes are gone): those are in neither
#   route table, and the operations want a session (401) in login mode and a person (403) in --dev.
set -euo pipefail
source "$REPO_ROOT/checks/20-connector-tokens-runs-and-jobs/lib.sh"
trap cleanup19 EXIT

export RUST_LOG=debug
conn_env
grep -q 'DEBUG' "$LOG_FILE" || fail "RUST_LOG=debug wasn't applied: no DEBUG line in the log"
rows() { db "SELECT count(*) FROM connector_tokens" | jq -r '.[0]'; }
C20_TOKENS=/api/v1/me/connector-tokens

# 1. Minting's refusals, each storing nothing. They are sent by one conn.py, in this order, and
# each answer is then judged as a single mint's is: a Python process a request was 0.8 s of this
# check, and 2.3 s for section 8's mints.
mint_refused() { # NAME STATUS: $W/NAME.json is a mint refused with STATUS, the contract's problem
  # naming the member it refuses
  jqe "$1" '.status == ($s | tonumber) and .body.status == ($s | tonumber) and .body.code == "invalid_request"
    and (.body.errors | length == 1) and .body.errors[0].in == "body"' --arg s "$2"
}
REFUSALS=()
: >"$W/refusals.jsonl"
refuse() { # NAME STATUS RAW [COOKIE]: queues the mint; refusals_sent sends and judges the queue
  jq -cn --arg file "$1" --arg raw "$3" --arg cookie "${4:-$ALICE}" '{$file, $raw, $cookie}' >>"$W/refusals.jsonl"
  REFUSALS+=("$1 $2")
}
refusals_sent() {
  local r
  cnj refusals mints --cookie="$ALICE" --out "$W" <"$W/refusals.jsonl"
  jqe refusals '.sent == ($n | tonumber)' --arg n "${#REFUSALS[@]}"
  for r in "${REFUSALS[@]}"; do mint_refused "${r% *}" "${r#* }"; done
  REFUSALS=()
  : >"$W/refusals.jsonl"
}
GOOD='"tools": ["shell_run"], "targets": ["dev-ssh"], "ttl_s": 3600'
refuse m-array 400 '[]'
refuse m-extra 400 "{\"name\": \"x\", $GOOD, \"x\": 1}"
refuse m-noname 400 "{$GOOD}"
refuse m-empty 400 "{\"name\": \"\", $GOOD}"
refuse m-long 400 "{\"name\": \"$(printf 'n%.0s' {1..65})\", $GOOD}"
refuse m-ctl 400 "{\"name\": \"a\\nb\", $GOOD}"
refuse m-notools 400 '{"name": "x", "tools": [], "targets": ["dev-ssh"], "ttl_s": 3600}'
refuse m-open 400 '{"name": "x", "tools": ["session_open"], "targets": ["dev-ssh"], "ttl_s": 3600}'
refuse m-dupt 400 '{"name": "x", "tools": ["shell_run", "shell_run"], "targets": ["dev-ssh"], "ttl_s": 3600}'
refuse m-notargets 400 '{"name": "x", "tools": ["shell_run"], "targets": [], "ttl_s": 3600}'
refuse m-dupg 400 '{"name": "x", "tools": ["shell_run"], "targets": ["dev-ssh", "dev-ssh"], "ttl_s": 3600}'
refuse m-nope 400 '{"name": "x", "tools": ["shell_run"], "targets": ["nope-ssh"], "ttl_s": 3600}'
refuse m-bob 400 "{\"name\": \"x\", $GOOD}" "$BOB"
refuse m-short 400 '{"name": "x", "tools": ["shell_run"], "targets": ["dev-ssh"], "ttl_s": 299}'
refuse m-longttl 400 '{"name": "x", "tools": ["shell_run"], "targets": ["dev-ssh"], "ttl_s": 86401}'
refuse m-strttl 400 '{"name": "x", "tools": ["shell_run"], "targets": ["dev-ssh"], "ttl_s": "3600"}'
refuse m-big 413 "$(python3 -I -c 'import json; print(json.dumps({"name": "x" * 5000, "tools": ["shell_run"], "targets": ["dev-ssh"], "ttl_s": 3600}))')"
refusals_sent
jqe m-nope '.body.errors[0].name == "/targets" and (.body.errors[0].detail | contains("you may not use target nope-ssh"))'
jqe m-bob '.body.errors[0].name == "/targets" and (.body.errors[0].detail | contains("you may not use target dev-ssh"))'
for r in m-extra:/x m-noname:/name m-empty:/name m-long:/name m-ctl:/name m-notools:/tools m-open:/tools m-dupt:/tools \
  m-notargets:/targets m-dupg:/targets m-short:/ttl_s m-longttl:/ttl_s m-strttl:/ttl_s m-array: m-big:; do
  jqe "${r%%:*}" '.body.errors[0].name == $p' --arg p "${r#*:}"
done
[[ $(rows) == 0 ]] || fail "a refused mint stored a row: $(db 'SELECT id, name FROM connector_tokens')"
echo "ok: minting's refusals store nothing"

# 2. Mint `nightly`: the answer, the list, the log line and the audit entry.
mark
mint t1 "$ALICE" nightly fs_read,shell_run dev-ssh 3600
T1=$CT
T1_ID=$CT_ID
jqe t1 '(.body | keys_unsorted == ["id", "agent", "token", "name", "tools", "targets", "created_at", "expires_at"])
  and .body.agent == ($id + "/for:" + $u)
  and .body.name == "nightly" and .body.tools == ["shell_run", "fs_read"] and .body.targets == ["dev-ssh"]
  and ((.body.expires_at | fromdateiso8601) - (.body.created_at | fromdateiso8601) == 3600)' --arg id "$T1_ID" --arg u "$AU"
since_has 'connector token created' "connector=\"?$T1_ID" 'name="?nightly' "user=\"?$AU" ||
  fail "no 'connector token created' line for $T1_ID"
audit_has connector_token.created "^$AU\$" "^$T1_ID\$" \
  '.name == "nightly" and .tools == ["shell_run", "fs_read"] and .targets == ["dev-ssh"] and has("expires_at")'
cnj l-alice list --cookie="$ALICE"
jqe l-alice '.status == 200 and (.body | keys == ["items", "next_cursor"]) and .body.next_cursor == null
  and (.body.items | length == 1)
  and (.body.items[0] | keys_unsorted == ["id", "name", "tools", "targets", "created_at", "expires_at", "last_used_at",
    "agent", "sessions", "jobs", "killed", "etag"])
  and .body.items[0].id == $id and .body.items[0].last_used_at == null' --arg id "$T1_ID"
if grep -qF -- "$T1" "$W/l-alice.json"; then fail "the token list holds the token"; fi
cnj l-bob list --cookie="$BOB"
jqe l-bob '.status == 200 and .body == {"items": [], "next_cursor": null}'
echo "ok: a mint's answer, list, log line and audit entry"

# 3. The matrix at /mcp.
opj d-list mcp --token "$T1" tools/list
jqe d-list '.status == 200 and ([.body.result.tools[].name] == ["session_open", "session_close", "shell_run", "fs_read"])'
mark
opj o1 tool --token "$T1" session_open '{"target": "dev-ssh", "open_key": "k1"}'
ok_tool o1
H1=$(jqr o1 .sc.handle)
CP="$T1_ID/for:$AU"
since_has 'agent session open' "handle=\"?$H1" "principal=\"?$CP" ||
  fail "no 'agent session open' line with handle $H1 and principal $CP"
SID=$(session_of "$H1")
[[ $SID =~ ^s-[0-9a-f]{24}$ ]] || fail "no session id for $H1 in the log"
MARKER=M$RANDOM$RANDOM
opj r1 tool --token "$T1" shell_run "{\"handle\": \"$H1\", \"cmd\": \"printf $MARKER >f20.txt; echo $MARKER\", \"login\": false}"
ok_tool r1
jqe r1 '.sc.exit_code == 0 and (.sc.head | contains($m))' --arg m "$MARKER"
opj f1 tool --token "$T1" fs_read "{\"handle\": \"$H1\", \"path\": \"$SSHD_DIR/home/f20.txt\"}"
ok_tool f1
jqe f1 '.sc.content == $m' --arg m "$MARKER"
J0=j-000000000000000000000000
for t in fs_write shell_write wait_event; do
  case $t in
    fs_write) a="{\"handle\": \"$H1\", \"path\": \"/tmp/t20\", \"if_match\": \"absent\", \"content\": \"x\"}" ;;
    shell_write) a="{\"handle\": \"$H1\", \"job\": \"$J0\", \"chars\": \"x\"}" ;;
    wait_event) a="{\"handle\": \"$H1\", \"job\": \"$J0\"}" ;;
  esac
  opj "x-$t" tool --token "$T1" "$t" "$a"
  err_tool "x-$t" forbidden
  jqe "x-$t" '.sc.message == ("this connector token may not call " + $t)' --arg t "$t"
done
opj x-args tool --token "$T1" fs_write '{"nonsense": 1}'
err_tool x-args forbidden
opj x-lab tool --token "$T1" session_open '{"target": "lab-ssh", "open_key": "k2"}'
err_tool x-lab not_found
opj x-sudo tool --token "$T1" shell_run "{\"handle\": \"$H1\", \"cmd\": \"true\", \"sudo\": true, \"sudo_secret_ref\": \"dev-sudo\"}"
err_tool x-sudo forbidden
jqe x-sudo '.sc.message | contains("hosted MCP clients")'
opj x-obo tool --token "$T1" shell_run "{\"handle\": \"$H1\", \"cmd\": \"true\", \"on_behalf_of\": \"$AU\"}"
err_tool x-obo invalid_request
cnj l-used list --cookie="$ALICE"
jqe l-used '.body.items[0].last_used_at | type == "string"'
echo "ok: the token's tools and targets"

# 4. Its principal: the certificate's key ID and the recordings list.
certs_of "$SSHD_AUTH_LOG" "$W/certs"
[[ -s $W/certs ]] || fail "the sshd recorded no certificate"
cert_info "$(tail -n 1 "$W/certs")" >"$W/cert.json"
jq -e --arg p "agent:$CP/s:$SID" '.key_id == $p' "$W/cert.json" >/dev/null ||
  fail "the certificate's key ID is $(jq -c .key_id "$W/cert.json"), want agent:$CP/s:$SID"
recs() { # NAME COOKIE
  HTTP_STATUS=$(curl -sS -k -o "$W/$1.json" -w '%{http_code}' -H 'Sec-Fetch-Site: same-origin' \
    -b "__Host-salsa_session=$2" "$PUBLIC/api/v1/recordings") || fail "recording_list failed"
  [[ $HTTP_STATUS == 200 ]] || fail "$1: recording_list answered $HTTP_STATUS"
}
recs rec-alice "$ALICE"
jqe rec-alice 'any(.items[]; .id == $s and .kind == "agent" and .principal == $p and .who == "nightly for alice@example.test")' \
  --arg s "$SID" --arg p "$CP"
recs rec-bob "$BOB"
jqe rec-bob 'all(.items[]; .id != $s)' --arg s "$SID"
echo "ok: the principal $CP, its key ID and its recording"

# 5. Refusals, each with its logged reason.
mark
opj b-mal mcp --token salsa_ct_short tools/list
bearer_refused b-mal
refused request token malformed
UNKNOWN=salsa_ct_$(python3 -I -c 'import base64, os; print(base64.urlsafe_b64encode(os.urandom(32)).rstrip(b"=").decode())')
mark
opj b-unk mcp --token "$UNKNOWN" tools/list
bearer_refused b-unk
refused request token unknown
mint t2 "$ALICE" expiring shell_run dev-ssh
T2=$CT
T2_ID=$CT_ID
db "UPDATE connector_tokens SET expires_at = CAST(strftime('%s', 'now') AS INTEGER) - 1 WHERE id = ?" "$T2_ID" >/dev/null
mark
opj b-exp mcp --token "$T2" tools/list
bearer_refused b-exp
refused request token expired
since_has 'request refused' 'reason="?expired' "connector=\"?$T2_ID" || fail "the expired refusal doesn't name $T2_ID"
cnj l-exp list --cookie="$ALICE"
jqe l-exp 'all(.body.items[]; .id != $id)' --arg id "$T2_ID"
mint t3 "$ALICE" elsewhere shell_run dev-ssh
T3=$CT
T3_ID=$CT_ID
db "UPDATE connector_tokens SET audience = 'https://other.example/mcp' WHERE id = ?" "$T3_ID" >/dev/null
mark
opj b-aud mcp --token "$T3" tools/list
bearer_refused b-aud
refused request token audience
: >"$W/b-api.hdr"
st=$(curl -sS -k -o "$W/b-api.body" -D "$W/b-api.hdr" -w '%{http_code}' -H "Authorization: Bearer $T1" "$PUBLIC/api/v1/sessions")
[[ $st == 401 ]] && grep -qi '^www-authenticate: DPoP algs="ES256"' "$W/b-api.hdr" ||
  fail "a connector token at /api/v1: HTTP $st, $(grep -i '^www-authenticate' "$W/b-api.hdr")"
echo "ok: malformed, unknown, expired and audience refusals, and /api/v1"

# 6. A restart on the same state: the token still works.
cp "$LOG_FILE" "$W/log-before-restart"
oauth_restart
opj after-restart mcp --token "$T1" tools/list
jqe after-restart '.status == 200'
opj h1-gone tool --token "$T1" shell_run "{\"handle\": \"$H1\", \"cmd\": \"true\"}"
err_tool h1-gone session_expired
echo "ok: the token outlives a restart"

# 7. Revoking.
mark
opj o2 tool --token "$T1" session_open '{"target": "dev-ssh", "open_key": "k3"}'
ok_tool o2
H2=$(jqr o2 .sc.handle)
SID2=$(session_of "$H2")
cnj rv-bob revoke --cookie="$BOB" "$T1_ID"
jqe rv-bob '.status == 404 and .body.code == "not_found"'
cnj rv-bad revoke --cookie="$ALICE" --if-match '' "$T1_ID"
jqe rv-bad '.status == 428 and .body.code == "precondition_required"'
cnj rv-stale revoke --cookie="$ALICE" --if-match '"0"' "$T1_ID"
jqe rv-stale '.status == 412 and .body.code == "stale"'
cnj l-tag list --cookie="$ALICE"
T1_TAG=$(jq -r --arg id "$T1_ID" '.body.items[] | select(.id == $id) | .etag' "$W/l-tag.json")
[[ $T1_TAG == '"'* ]] || fail "no tag for $T1_ID in alice's list: $(head -c 400 "$W/l-tag.json")"
mark
cnj rv revoke --cookie="$ALICE" --if-match "$T1_TAG" "$T1_ID"
jqe rv '.status == 204'
since_has 'connector token revoked' "connector=\"?$T1_ID" 'sessions="?1' ||
  fail "no 'connector token revoked' line for $T1_ID with sessions 1"
audit_has connector_token.revoked "^$AU\$" "^$T1_ID\$" '.name == "nightly" and .sessions == 1'
audit_has session.closed "^$CP\$" "^$SID2\$" '.kind == "agent" and .reason == "closed"'
mark
opj after-rv mcp --token "$T1" tools/list
bearer_refused after-rv
refused request token unknown
cnj l-rv list --cookie="$ALICE"
jqe l-rv 'all(.body.items[]; .id != $id)' --arg id "$T1_ID"
echo "ok: revoking ends the token and its session"

# 8. At most 50 unexpired tokens.
cnj l-cap list --cookie="$ALICE"
jqe l-cap '.body.next_cursor == null'
have=$(jqr l-cap '.body.items | length')
[[ $have -lt 50 ]] || fail "alice has $have unexpired tokens before the cap is filled"
jq -cn --argjson have "$have" 'range($have; 50) | "cap-\(.)"
  | {file: ., body: {name: ., tools: ["shell_run"], targets: ["dev-ssh"], ttl_s: 300}}' >"$W/cap.jsonl"
cnj cap mints --cookie="$ALICE" --out "$W" <"$W/cap.jsonl"
jqe cap '.sent == 50 - ($have | tonumber)' --arg have "$have"
for ((i = have; i < 50; i++)); do minted "cap-$i"; done
refuse m-51 400 '{"name": "one-too-many", "tools": ["shell_run"], "targets": ["dev-ssh"], "ttl_s": 300}'
refusals_sent
echo "ok: the 51st unexpired token is refused"

# 9. Hygiene: no token in the log or the state directory; rows hold SHA-256 hashes.
sleep 1
[[ $(wc -l <"$W/tokens.txt") -ge 50 ]] || fail "too few tokens were collected: $(wc -l <"$W/tokens.txt")"
if grep -rlF -f "$W/tokens.txt" "$W/log-before-restart" "$LOG_FILE" "$STATE" 2>/dev/null; then
  fail "a connector token is in the files above"
fi
python3 -I - "$STATE/salsa.db" "$T3" "$T3_ID" <<'PY'
import hashlib
import sqlite3
import sys

db, token, tid = sys.argv[1:4]
c = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
rows = c.execute("SELECT id, token_sha256 FROM connector_tokens").fetchall()
if not rows or not all(isinstance(h, bytes) and len(h) == 32 for _, h in rows):
    sys.exit(f"FAIL: connector_tokens' hashes aren't 32-byte blobs: {rows[:3]}")
if dict(rows).get(tid) != hashlib.sha256(token.encode()).digest():
    sys.exit(f"FAIL: {tid}'s row doesn't hold its token's SHA-256")
PY
echo "ok: tokens stay out of the log and the state directory"

# 10. The routes: the old page's are in neither table; the contract's operations want a session.
"$SALSA_BIN" routes --json >"$W/routes.json" || fail "salsa routes --json failed"
"$SALSA_BIN" routes --dev --json >"$W/dev-routes.json" || fail "salsa routes --dev --json failed"
for f in routes dev-routes; do
  jq -e 'all(.routes[]; .path | startswith("/api/oauth/connector-tokens") | not)' "$W/$f.json" >/dev/null ||
    fail "$f.json still has the old page's /api/oauth/connector-tokens routes"
done
for r in "GET $C20_TOKENS" "POST $C20_TOKENS" "DELETE $C20_TOKENS/$T3_ID"; do
  st=$(curl -sS -k -o "$W/r.body" -w '%{http_code}' -X "${r% *}" -H 'Sec-Fetch-Site: same-origin' -H 'If-Match: *' \
    -H 'Content-Type: application/json' --data-binary '{}' "$PUBLIC${r#* }")
  [[ $st == 401 ]] && jq -e '.code == "unauthenticated"' "$W/r.body" >/dev/null ||
    fail "$r without a session: HTTP $st, $(head -c 300 "$W/r.body")"
done
for p in /api/oauth/connector-tokens /api/oauth/connector-tokens/revoke; do
  st=$(curl -sS -k -o /dev/null -w '%{http_code}' -X POST -H 'Sec-Fetch-Site: same-origin' \
    -b "__Host-salsa_session=$ALICE" -H 'Content-Type: application/json' --data-binary '{}' "$PUBLIC$p")
  [[ $st == 404 ]] || fail "POST $p with alice's session: HTTP $st, want 404"
done
salsa_stop || fail "salsa serve didn't stop cleanly"
salsa_start
for r in "GET $C20_TOKENS" "POST $C20_TOKENS" "DELETE $C20_TOKENS/$T3_ID"; do
  st=$(curl -sS -k -o "$W/r.body" -w '%{http_code}' -X "${r% *}" -H 'Sec-Fetch-Site: same-origin' -H 'If-Match: *' \
    -H 'Content-Type: application/json' --data-binary '{"name": "x", "tools": ["shell_run"], "targets": ["dev-ssh"], "ttl_s": 3600}' \
    "$SALSA_URL${r#* }")
  [[ $st == 403 ]] && jq -e '.code == "forbidden"' "$W/r.body" >/dev/null ||
    fail "--dev: $r: HTTP $st, $(head -c 300 "$W/r.body")"
done
echo "ok: the routes"
