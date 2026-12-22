#!/usr/bin/env bash
# Gate 16: the recordings API and who may play what, black-box. The API is the contract's
# `recording_list` (`GET /api/v1/recordings`) and `recording_cast`, which the old page's
# `/api/recordings` routes were: its list is `{items, next_cursor}`, its refusals problem details.
# - --dev: a session is listed `live` while it runs, with the list's exact shape, then `complete`;
#   its cast is 200 with the asciicast content type, attachment name and no-store, a version 2
#   first line, and `recording played` logged; unknown and malformed ids are 404 not_found; a
#   tampered recording is 409 recording_invalid.
# - Login mode with `[recording] auditor_role = "audit"` and a test IdP: alice (ops) and bob (lab)
#   each record a session; carol holds audit. Alice lists and plays only hers, and gets 403
#   forbidden for bob's, for an unknown id and for a malformed one; carol lists and plays both, and
#   gets 404 for an unknown id; a cross-site fetch is 403; no session is 401.
set -euo pipefail
source "$REPO_ROOT/checks/16-terminal-recording-and-playback/lib.sh"
trap cleanup16 EXIT

ZERO=s-000000000000000000000000
list_has() { # JQ_FILTER
  req GET /api/v1/recordings "${H[@]}"
  [[ $HTTP_STATUS == 200 ]] && jq -e "$1" "$RESP" >/dev/null
}

# --- --dev --------------------------------------------------------------------------------------
H=()
rec_serve api
term_bg live '{"wait_prompt": true}' "$(ty "printf 'LIVE-%s\n' OK")" "$(waitfor LIVE-OK)" '{"sleep_ms": 4000}'
until_ok 5 list_has "any(.items[]; .id == \"$SID\")" || fail "recording_list doesn't list $SID"
jq -e --arg id "$SID" '(keys_unsorted == ["items", "next_cursor"]) and .next_cursor == null and (.items[] | select(.id == $id) |
    (keys_unsorted == ["id", "kind", "target", "principal", "who", "started_at", "duration_ms", "state", "bytes", "verification"])
    and .kind == "terminal" and .target == "dev-ssh" and .who == "dev" and .principal == "dev" and .state == "live"
    and (.bytes | type == "number") and .verification == null)' "$RESP" >/dev/null || fail "the live session's entry: $(head -c 600 "$RESP")"
req GET "/api/v1/recordings/$SID/cast"
[[ $HTTP_STATUS == 200 ]] || fail "the live recording's cast answered $HTTP_STATUS"
[[ $(header content-type) == application/x-asciicast* ]] || fail "the cast's content type is $(header content-type)"
[[ $(header content-disposition) == "attachment; filename=\"$SID.cast\"" ]] ||
  fail "the cast's content disposition is $(header content-disposition)"
[[ $(header cache-control) == *no-store* ]] || fail "the cast's cache control is $(header cache-control)"
head -n 1 "$RESP" | jq -e '.version == 2' >/dev/null || fail "the cast's first line is $(head -n 1 "$RESP")"
log_has 'recording played' "recording=\"?$SID\"?( |\$)" 'principal="?dev"?( |$)' 'format="?cast"?( |$)' ||
  fail "no 'recording played' line for $SID"
wait "$BG_PID" || fail "the live session's probe failed: $(tail -c 400 "$W/live/probe.err")"
until_ok 10 list_has "any(.items[]; .id == \"$SID\" and .state == \"complete\")" ||
  fail "after its Close, $SID isn't listed complete: $(head -c 600 "$RESP")"
for id in "$ZERO" abc; do
  req GET "/api/v1/recordings/$id/cast"
  [[ $HTTP_STATUS == 404 ]] || fail "--dev: the cast of $id answered $HTTP_STATUS, want 404"
  problem not_found
done
F=$(rfile "$SID")
cp "$F" "$W/orig.rec"
rec tamper "$F" flip-seal 0
req GET "/api/v1/recordings/$SID/cast"
[[ $HTTP_STATUS == 409 ]] || fail "--dev: a tampered recording's cast answered $HTTP_STATUS, want 409"
problem recording_invalid
cp "$W/orig.rec" "$F"
salsa_stop || fail "salsa serve didn't stop cleanly"

# --- login mode ---------------------------------------------------------------------------------
PORT=$(held_port)
PUBLIC=https://localhost:$PORT
BASE=""
STATE=$W/login
idp_start
# [admin] step_up = false (step-up off: the IdP's sign-in isn't a passkey, and seeing someone else's screen needs one; step-up is the Rust tests' and app-step-up-seen.spec.ts's).
login_config "$W/login.toml" "$(printf '[recording]\nauditor_role = "audit"\n\n[admin]\nstep_up = false')"
add_target dev-ssh ops
add_target lab-ssh lab
for g in "alice ops" "bob lab" "carol audit"; do
  read -r who role <<<"$g"
  tcli "grant-$who" user grant "$who@example.test" "$role"
  want_rc "grant-$who" 0
done
login_start "$W/login.toml"
for who in alice bob carol; do sign_in "$W/$who.jar" "$who@example.test"; done
probe "$W/alice.jar" --target dev-ssh --cmd "printf 'ALICE-%s\n' OK" --dump-diffs "$W/alice.diffs" >"$W/alice.probe" ||
  fail "alice's session failed: $(cat "$W/alice.probe")"
probe "$W/bob.jar" --target lab-ssh --cmd "printf 'BOB-%s\n' OK" --dump-diffs "$W/bob.diffs" >"$W/bob.probe" ||
  fail "bob's session failed: $(cat "$W/bob.probe")"
SO=(-H 'Sec-Fetch-Site: same-origin')
H=(-b "$W/carol.jar" "${SO[@]}")
until_ok 10 list_has '[.items[] | select(.state == "complete")] | length == 2' ||
  fail "carol, an auditor, doesn't list both recordings complete: $(head -c 600 "$RESP")"
A=$(jq -r '.items[] | select(.who == "alice@example.test") | .id' "$RESP")
B=$(jq -r '.items[] | select(.who == "bob@example.test") | .id' "$RESP")
[[ $A == s-* && $B == s-* ]] || fail "carol's list doesn't name alice's and bob's recordings: $(head -c 600 "$RESP")"
jq -e --arg a "$A" '.items[] | select(.id == $a) | .target == "dev-ssh" and (.principal | startswith("u-"))' \
  "$RESP" >/dev/null || fail "alice's entry: $(head -c 600 "$RESP")"

# Alice: only hers.
H=(-b "$W/alice.jar" "${SO[@]}")
list_has ".items | length == 1 and .[0].id == \"$A\" and .[0].who == \"alice@example.test\"" ||
  fail "alice's list: $(head -c 600 "$RESP")"
req GET "/api/v1/recordings/$A/cast" "${H[@]}"
[[ $HTTP_STATUS == 200 ]] || fail "alice's own cast answered $HTTP_STATUS"
grep -qF ALICE-OK "$RESP" || fail "alice's cast lacks her output"
for id in "$B" "$ZERO" abc; do
  req GET "/api/v1/recordings/$id/cast" "${H[@]}"
  [[ $HTTP_STATUS == 403 ]] || fail "alice: the cast of $id answered $HTTP_STATUS, want 403"
  problem forbidden
done
req GET /api/v1/recordings -b "$W/alice.jar" -H 'Sec-Fetch-Site: cross-site'
[[ $HTTP_STATUS == 403 ]] || fail "a cross-site recording_list answered $HTTP_STATUS, want 403"
req GET /api/v1/recordings "${SO[@]}"
[[ $HTTP_STATUS == 401 ]] || fail "recording_list without a session answered $HTTP_STATUS, want 401"

# Bob: only his.
H=(-b "$W/bob.jar" "${SO[@]}")
list_has ".items | length == 1 and .[0].id == \"$B\" and .[0].who == \"bob@example.test\"" ||
  fail "bob's list: $(head -c 600 "$RESP")"
req GET "/api/v1/recordings/$A/cast" "${H[@]}"
[[ $HTTP_STATUS == 403 ]] || fail "bob: alice's cast answered $HTTP_STATUS, want 403"

# Carol, the auditor: both, and 404 for what doesn't exist.
H=(-b "$W/carol.jar" "${SO[@]}")
for id in "$A" "$B"; do
  req GET "/api/v1/recordings/$id/cast" "${H[@]}"
  [[ $HTTP_STATUS == 200 ]] || fail "carol: the cast of $id answered $HTTP_STATUS"
done
req GET "/api/v1/recordings/$ZERO/cast" "${H[@]}"
[[ $HTTP_STATUS == 404 ]] || fail "carol: an unknown recording answered $HTTP_STATUS, want 404"
problem not_found
log_has 'recording played' "recording=\"?$A\"?( |\$)" 'principal="?u-[0-9a-f]{24}"?( |$)' ||
  fail "no 'recording played' line naming a user for $A"
echo "ok: --dev lists and plays; in login mode owners see theirs and the auditor sees all"
