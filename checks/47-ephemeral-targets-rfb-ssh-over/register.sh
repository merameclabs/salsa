#!/usr/bin/env bash
# Gate 47: sandbox targets over REST, black-box, as --dev's agent.
# - Without [sandboxes], registration is target_denied.
# - With it (max_ttl_s 120): a vnc sandbox behind `testenv wsproxy` (wanting a token) and websockify,
#   with the token as a held header: 201 and TargetRegistered exactly; its row (source agent, owner
#   dev, the header with a null secret); an ssh sandbox's principal and user CA; the same name again
#   is 200; each invalid body 400.
# - A session on it, through the front with the held header.
# - DELETE: 204, then 404; its session ends (session_expired); the audit's reasons.
# - An admin's `salsa target remove`: its session ends (target_removed); the edge forgets the held values.
# - A 10 s TTL: the session ends and the row goes, `expired`.
# - The 17th sandbox target is 409.
# - After a restart: no agent rows, each audited `restart`.
# - The token is in no log, no audit entry and not in salsa.db.
set -euo pipefail
source "$REPO_ROOT/checks/47-ephemeral-targets-rfb-ssh-over/lib.sh"
trap cleanup47 EXIT

TOKEN=tok-$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')
HEADER=e2b-traffic-access-token
sshd_start
vnc_start V
websockify_start WV "$V_PORT"
wsproxy_start PV --to "127.0.0.1:$WV_PORT" --require-header "$HEADER=$TOKEN"
VURL="wss://localhost:$PV_PORT/websockify"
vnc_body() { # NAME [TTL_MS]
  jq -cn --arg n "$1" --arg u "$VURL" --arg p "$PV_PIN" --arg h "$HEADER" --arg t "$TOKEN" --argjson ttl "${2:-60000}" \
    '{name: $n, kind: "vnc", url: $u, cert_sha256: $p, headers: {($h): $t}, ttl_ms: $ttl}'
}
now() { date +%s; } # wall clock: held against the targets' expires_at, which are on it
at_s() { date -d "$1" +%s; }

# --- 1. No [sandboxes] ---------------------------------------------------------------------------
ws_env ""
rest r0 POST /targets "$(vnc_body sbx-r0)"
status_is r0 403
jq -e '.json.error.code == "target_denied"' "$W/r0.json" >/dev/null || fail "no [sandboxes]: $(cat "$W/r0.json")"
salsa_stop
echo "ok: without [sandboxes], registration is target_denied"

# --- 2. Registration --------------------------------------------------------------------------------
ws_env "$(sandboxes_toml 120)"
rest r1 POST /targets "$(vnc_body sbx-r1)"
status_is r1 201
jq -e --arg u "$VURL" '(.json | keys_unsorted) == ["name", "kind", "url", "expires_at", "principal", "user_ca"]
    and .json.name == "sbx-r1" and .json.kind == "vnc" and .json.url == $u and .json.principal == null
    and .json.user_ca == null' "$W/r1.json" >/dev/null || fail "TargetRegistered: $(cat "$W/r1.json")"
E=$(at_s "$(jq -r .json.expires_at "$W/r1.json")")
((E >= $(now) + 50 && E <= $(now) + 70)) || fail "expires_at $(jq -r .json.expires_at "$W/r1.json") isn't 60 s on"
rows "$W/l1.json"
row "$W/l1.json" sbx-r1 | jq -e --arg h "$HEADER" --arg u "$VURL" '.source == "agent" and .owner == "dev" and .url == $u
    and .headers == [{name: $h, secret: null}] and (.expires_at | type == "string") and .roles == []' >/dev/null ||
  fail "sbx-r1's row: $(row "$W/l1.json" sbx-r1)"
sshd_allow sbx-r2
rest r2 POST /targets "$(jq -cn --arg u "tcp://127.0.0.1:$SSHD_PORT" --arg user "$SSHD_USER" --arg k "$SSHD_HOSTKEY" \
  '{name: "sbx-r2", kind: "ssh", url: $u, user: $user, host_key_sha256: $k}')"
status_is r2 201
CA_KEY=$("$SALSA_BIN" ca show --state-dir "$SALSA_STATE" | awk '{print $1" "$2}')
jq -e --arg p "sbx-r2/$SSHD_USER" --arg ca "$CA_KEY" '.json.principal == $p and (.json.user_ca | startswith($ca))' "$W/r2.json" >/dev/null ||
  fail "an ssh sandbox's principal and user_ca: $(cat "$W/r2.json") (salsa ca show: $CA_KEY)"
E=$(at_s "$(jq -r .json.expires_at "$W/r2.json")")
((E >= $(now) + 110 && E <= $(now) + 130)) || fail "the default ttl over max_ttl_s 120: expires_at $(jq -r .json.expires_at "$W/r2.json")"
rest r1b POST /targets "$(vnc_body sbx-r1)"
status_is r1b 200
echo "ok: 201 with TargetRegistered, the row, an ssh sandbox's principal and user CA, and 200 for the same name"

# --- 3. Invalid bodies ---------------------------------------------------------------------------------
NINE=$(jq -cn '[range(9) | {key: "x-h\(.)", value: "value-\(.)"}] | from_entries')
i=0
while IFS= read -r body; do
  i=$((i + 1))
  rest "bad$i" POST /targets "$body"
  status_is "bad$i" 400
  jq -e '.json.error.code == "invalid_request"' "$W/bad$i.json" >/dev/null || fail "invalid body $i: $(cat "$W/bad$i.json")"
done < <(
  b=$(vnc_body sbx-x)
  jq -c '.name = "box-1"' <<<"$b"
  jq -c '.kind = "rdp"' <<<"$b"
  jq -c '.url = "ws://localhost:1/"' <<<"$b"
  jq -c '.url = "wss://user@localhost:1/"' <<<"$b"
  jq -c '.user = "dev"' <<<"$b"
  jq -cn --arg u "tcp://127.0.0.1:$SSHD_PORT" --arg k "$SSHD_HOSTKEY" '{name: "sbx-x", kind: "ssh", url: $u, host_key_sha256: $k}'
  jq -c '.headers = {"Host": "value-1"}' <<<"$b"
  jq -c --argjson h "$NINE" '.headers = $h' <<<"$b"
  jq -c '.headers = {"x-h": "line\nbreak"}' <<<"$b"
  jq -c '.ttl_ms = 9999' <<<"$b"
  jq -c '.ttl_ms = 120001' <<<"$b"
  jq -cn --arg z "$(printf '0%.0s' {1..64})" '{name: "sbx-x", kind: "vnc", url: "tcp://127.0.0.1:1", cert_sha256: $z}'
)
((i == 12)) || fail "ran $i invalid bodies, want 12"
echo "ok: twelve invalid bodies are 400 invalid_request"

# --- 4. A session through the held header ------------------------------------------------------------
call s1 session_open '{"target": "sbx-r1", "open_key": "r-1"}'
ok s1
H1=$(jq -er .sc.handle "$W/s1.json")
SID1=$(sid_of "$H1")
wslog PV --arg h "$HEADER" 'any(.[]; .status == 101 and (.headers | index($h)) != null)' ||
  fail "the session's upgrade didn't carry the held header: $(tail -c 600 "$PV_LOG")"
echo "ok: a session on the registered sandbox, through its front with the held header"

# --- 5. DELETE -------------------------------------------------------------------------------------------
rest d1 DELETE /targets/sbx-r1
status_is d1 204
rest d2 DELETE /targets/sbx-r1
status_is d2 404
call s2 observe "$(jq -cn --arg h "$H1" '{handle: $h}')"
failed_with s2 session_expired
[[ $(removed_reason sbx-r1) == removed ]] || fail "target.removed for sbx-r1: '$(removed_reason sbx-r1)'"
[[ $(closed_reason "$SID1") == target_removed ]] || fail "session.closed for $SID1: '$(closed_reason "$SID1")'"
echo "ok: DELETE is 204 then 404; its session ended, audited removed and target_removed"

# --- 5b. An admin's removal ----------------------------------------------------------------------------
# `salsa target remove` deletes the row from the CLI's process: the edge forgets (zeroizes) the held
# token once it sees the row gone, and its access sweep ends the session, as for any target an admin
# removes: the next call is session_expired.
rest a1 POST /targets "$(vnc_body sbx-r4)"
status_is a1 201
call s5 session_open '{"target": "sbx-r4", "open_key": "r-4"}'
ok s5
H5=$(jq -er .sc.handle "$W/s5.json")
SID5=$(sid_of "$H5")
"$SALSA_BIN" target remove sbx-r4 --state-dir "$SALSA_STATE" >"$W/a2.out" 2>&1 ||
  fail "salsa target remove sbx-r4: $(head -c 400 "$W/a2.out")"
wait_for 5 log_has 'held values forgotten' 'name=sbx-r4' || fail "no 'held values forgotten' for sbx-r4 after an admin's removal"
revoked() {
  call s7 observe "$(jq -cn --arg h "$H5" '{handle: $h}')"
  jq -e '.is_error == true and .sc.code == "session_expired"' "$W/s7.json" >/dev/null
}
wait_for 5 revoked || fail "the session on sbx-r4 outlived an admin's removal: $(head -c 400 "$W/s7.json")"
[[ $(closed_reason "$SID5") == target_removed ]] || fail "session.closed for $SID5: '$(closed_reason "$SID5")'"
echo "ok: an admin's removal ended its session (target_removed) and the edge forgot the held token"

# --- 6. Expiry --------------------------------------------------------------------------------------------
rest t1 POST /targets "$(vnc_body sbx-r3 10000)"
status_is t1 201
call s3 session_open '{"target": "sbx-r3", "open_key": "r-3"}'
ok s3
H3=$(jq -er .sc.handle "$W/s3.json")
SID3=$(sid_of "$H3")
expired() {
  call s4 observe "$(jq -cn --arg h "$H3" '{handle: $h}')"
  jq -e '.is_error == true and .sc.code == "session_expired"' "$W/s4.json" >/dev/null
}
wait_for 25 expired || fail "the session on a 10 s sandbox outlived it: $(head -c 400 "$W/s4.json")"
rows "$W/l2.json"
[[ $(row "$W/l2.json" sbx-r3) == null ]] || fail "sbx-r3 is still listed after its TTL"
[[ $(removed_reason sbx-r3) == expired ]] || fail "target.removed for sbx-r3: '$(removed_reason sbx-r3)'"
[[ $(closed_reason "$SID3") == target_expired ]] || fail "session.closed for $SID3: '$(closed_reason "$SID3")'"
echo "ok: a 10 s sandbox expired, ending its session (target_expired)"

# --- 7. Sixteen at most --------------------------------------------------------------------------------------
rows "$W/l3.json"
have=$(jq '[.targets[] | select(.source == "agent" and .owner == "dev")] | length' "$W/l3.json")
for ((n = have + 1; n <= 16; n++)); do
  rest "c$n" POST /targets "$(jq -cn --arg n "sbx-c$n" '{name: $n, kind: "vnc", url: "tcp://127.0.0.1:1"}')"
  status_is "c$n" 201
done
rest c17 POST /targets '{"name": "sbx-c17", "kind": "vnc", "url": "tcp://127.0.0.1:1"}'
status_is c17 409
jq -e '.json.error.code == "precondition_failed" and (.json.error.message | contains("16"))' "$W/c17.json" >/dev/null ||
  fail "the 17th: $(cat "$W/c17.json")"
echo "ok: a principal holds 16 sandbox targets; the 17th is 409"

# --- 8. The token stays secret, then a restart ---------------------------------------------------------------
nowhere "$TOKEN"
salsa_stop
SALSA_KEEP_STATE=1 salsa_start --config "$W/salsa.toml"
serve_env
rows "$W/l4.json"
jq -e '[.targets[] | select(.source == "agent")] | length == 0' "$W/l4.json" >/dev/null ||
  fail "agent rows survived a restart: $(jq -c '[.targets[] | select(.source == "agent") | .name]' "$W/l4.json")"
[[ $(removed_reason sbx-r2) == restart ]] || fail "target.removed for sbx-r2 after the restart: '$(removed_reason sbx-r2)'"
nowhere "$TOKEN"
echo "ok: the token is nowhere; a restart removed every sandbox target, audited restart"
