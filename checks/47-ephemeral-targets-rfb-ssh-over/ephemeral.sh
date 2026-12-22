#!/usr/bin/env bash
# Gate 47: session_open's ephemeral, black-box, as --dev's agent, on stand-ins
# without a required header: `testenv wsproxy` in front of websockify (a vnc testenv) and of
# websocat --binary (the test sshd).
# - An ephemeral vnc open: an image, target sbx- and 16 hex digits, expires_at in the JSON (after
#   target) and in the line, the row listed (source agent, owner dev).
# - The same open_key and URL: the same handle, created false; another URL: precondition_failed.
# - target with ephemeral: invalid_request; REST's POST /sessions with ephemeral: 400.
# - An ssh ephemeral named sbx-eph runs a job; one whose principal the sshd doesn't accept is
#   auth_failed, naming the principal and the user CA's key.
# - session_close removes the target (session_ended); an open that fails leaves no row; a 10 s TTL
#   ends the session.
# - A session's end removes only the registration it made: not the name registered again after an
#   admin removed it, nor a later ephemeral's of the same name.
set -euo pipefail
source "$REPO_ROOT/checks/47-ephemeral-targets-rfb-ssh-over/lib.sh"
trap cleanup47 EXIT

sshd_start
vnc_start V
websockify_start WV "$V_PORT"
websocat_start WS "$SSHD_PORT"
wsproxy_start PV --to "127.0.0.1:$WV_PORT"
wsproxy_start PS --to "127.0.0.1:$WS_PORT"
sshd_allow sbx-eph
ws_env "$(sandboxes_toml)"
VURL="wss://localhost:$PV_PORT/websockify"
SURL="wss://127.0.0.1:$PS_PORT/"
agent_rows() { rows "$W/rows.json" && jq '[.targets[] | select(.source == "agent")] | length' "$W/rows.json"; }
vnc_eph() { # URL KEY [TTL_MS]
  jq -cn --arg u "$1" --arg p "$PV_PIN" --arg k "$2" --argjson t "${3:-3600000}" \
    '{ephemeral: {kind: "vnc", url: $u, cert_sha256: $p, ttl_ms: $t}, open_key: $k}'
}
ssh_eph() { # NAME KEY
  jq -cn --arg n "$1" --arg u "$SURL" --arg p "$PS_PIN" --arg user "$SSHD_USER" --arg h "$SSHD_HOSTKEY" --arg k "$2" \
    '{ephemeral: {kind: "ssh", url: $u, cert_sha256: $p, user: $user, host_key_sha256: $h, name: $n}, open_key: $k}'
}

# --- 1. An ephemeral desktop ---------------------------------------------------------------------
call e1 session_open "$(vnc_eph "$VURL" e-1)"
ok e1
H1=$(jq -er .sc.handle "$W/e1.json")
T1=$(jq -er .sc.target "$W/e1.json")
[[ $T1 =~ ^sbx-[0-9a-f]{16}$ ]] || fail "the ephemeral target's name is '$T1'"
jq -e '(.images | length) == 1 and (.sc.expires_at | type == "string")
    and ((.sc | keys_unsorted) as $k | ($k | index("expires_at")) == ($k | index("target")) + 1)
    and (.line | test("target=sbx-[0-9a-f]{16} expires_at="))' "$W/e1.json" >/dev/null ||
  fail "the ephemeral open's result: $(jq -c '{sc, line}' "$W/e1.json")"
rows "$W/l1.json"
row "$W/l1.json" "$T1" | jq -e --arg u "$VURL" '.source == "agent" and .owner == "dev" and .url == $u' >/dev/null ||
  fail "$T1's row: $(row "$W/l1.json" "$T1")"
echo "ok: an ephemeral desktop: an image, $T1, expires_at, its row"

# --- 2. Retries ---------------------------------------------------------------------------------------
call e2 session_open "$(vnc_eph "$VURL" e-1)"
ok e2
jq -e --arg h "$H1" '.sc.handle == $h and .sc.created == false' "$W/e2.json" >/dev/null || fail "the retry: $(jq -c .sc "$W/e2.json")"
call e3 session_open "$(vnc_eph "$VURL?other=1" e-1)"
failed_with e3 precondition_failed
echo "ok: a retry with the same URL is the same session; another URL is precondition_failed"

# --- 3. target or ephemeral -----------------------------------------------------------------------------
call e4 session_open "$(vnc_eph "$VURL" e-4 | jq -c '.target = "dev-vnc"')"
failed_with e4 invalid_request
api POST /sessions "$(vnc_eph "$VURL" e-5 | jq -c '.target = "dev-ssh" | del(.open_key)')"
expect 400 invalid_request false
echo "ok: target with ephemeral is invalid_request; REST has no ephemeral"

# --- 4. ssh ---------------------------------------------------------------------------------------------
call s1 session_open "$(ssh_eph sbx-eph s-1)"
ok s1
HS=$(jq -er .sc.handle "$W/s1.json")
[[ $(jq -r .sc.target "$W/s1.json") == sbx-eph ]] || fail "the named ephemeral's target: $(jq -c .sc "$W/s1.json")"
call j1 shell_run "$(jq -cn --arg h "$HS" '{handle: $h, cmd: "printf eph-ok", login: false}')"
ok j1
jq -e '.sc.head == "eph-ok"' "$W/j1.json" >/dev/null || fail "shell_run on an ephemeral ssh sandbox: $(head -c 500 "$W/j1.json")"
CA_KEY=$("$SALSA_BIN" ca show --state-dir "$SALSA_STATE" | awk '{print $1" "$2}')
call s2 session_open "$(ssh_eph sbx-nope s-2)"
failed_with s2 auth_failed
jq -e --arg p "sbx-nope/$SSHD_USER" --arg ca "$CA_KEY" '.sc.message | contains($p) and contains($ca)' "$W/s2.json" >/dev/null ||
  fail "the ssh hint: $(jq -c .sc "$W/s2.json") (want $CA_KEY and sbx-nope/$SSHD_USER)"
echo "ok: an ephemeral ssh sandbox runs a job; a login it refuses names the principal and the user CA"

# --- 5. The target's end ---------------------------------------------------------------------------------
call c1 session_close "$(jq -cn --arg h "$H1" '{handle: $h}')"
ok c1
rows "$W/l2.json"
[[ $(row "$W/l2.json" "$T1") == null ]] || fail "$T1 outlived its session"
[[ $(removed_reason "$T1") == session_ended ]] || fail "target.removed for $T1: '$(removed_reason "$T1")'"
[[ $(row "$W/l2.json" sbx-nope) == null ]] || fail "sbx-nope outlived its failed open"
before=$(agent_rows)
call f1 session_open "$(vnc_eph "wss://localhost:$(free_port)/" f-1)"
failed_with f1 target_unavailable
[[ $(agent_rows) == "$before" ]] || fail "a failed ephemeral open left a row: $(cat "$W/rows.json")"
echo "ok: session_close removes the target (session_ended); a failed open leaves none"

# --- 5b. Only its own registration -------------------------------------------------------------------------
# The sequence: an ephemeral named sbx-shared, an admin's removal, the name registered
# again over REST with the same TTL; the session's end leaves that row. The access sweep ends the
# session (access_revoked) if it runs between the removal and the registration (once the name is
# dev's again, dev may use it and it goes on), so its close is either: what is checked is the row.
# ephemeral_tests.rs's test, whose edge runs no sweep, closes it after the registration always.
call g1 session_open "$(vnc_eph "$VURL" g-1 | jq -c '.ephemeral.name = "sbx-shared"')"
ok g1
HG=$(jq -er .sc.handle "$W/g1.json")
"$SALSA_BIN" target remove sbx-shared --state-dir "$SALSA_STATE" >"$W/g2.out" 2>&1 ||
  fail "salsa target remove sbx-shared: $(head -c 400 "$W/g2.out")"
rest g3 POST /targets "$(jq -cn --arg u "$VURL" --arg p "$PV_PIN" \
  '{name: "sbx-shared", kind: "vnc", url: $u, cert_sha256: $p, ttl_ms: 3600000}')"
status_is g3 201
call g4 session_close "$(jq -cn --arg h "$HG" '{handle: $h}')"
jq -e '.is_error == false or .sc.code == "session_expired"' "$W/g4.json" >/dev/null ||
  fail "call g4: want its close or session_expired, got: $(head -c 700 "$W/g4.json")"
rows "$W/l4.json"
[[ $(row "$W/l4.json" sbx-shared) != null ]] || fail "the session's close removed sbx-shared, registered since"
[[ $(removed_reason sbx-shared) != session_ended ]] || fail "sbx-shared was removed session_ended"
# Two ephemerals of one name, one after the other: the first's close leaves the second's.
call g5 session_open "$(vnc_eph "$VURL" g-5 | jq -c '.ephemeral.name = "sbx-twice"')"
ok g5
call g6 session_open "$(vnc_eph "$VURL" g-6 | jq -c '.ephemeral.name = "sbx-twice"')"
ok g6
call g7 session_close "$(jq -cn --arg h "$(jq -er .sc.handle "$W/g5.json")" '{handle: $h}')"
ok g7
call g8 observe "$(jq -cn --arg h "$(jq -er .sc.handle "$W/g6.json")" '{handle: $h}')"
ok g8
call g9 session_close "$(jq -cn --arg h "$(jq -er .sc.handle "$W/g6.json")" '{handle: $h}')"
ok g9
[[ $(removed_reason sbx-twice) == session_ended ]] || fail "target.removed for sbx-twice: '$(removed_reason sbx-twice)'"
rest g10 DELETE /targets/sbx-shared
status_is g10 204
echo "ok: a session's end removes only the registration it made"

# --- 6. The TTL ------------------------------------------------------------------------------------------
call t1 session_open "$(vnc_eph "$VURL" t-1 10000)"
ok t1
HT=$(jq -er .sc.handle "$W/t1.json")
TT=$(jq -er .sc.target "$W/t1.json")
expired() {
  call t2 observe "$(jq -cn --arg h "$HT" '{handle: $h}')"
  jq -e '.is_error == true and .sc.code == "session_expired"' "$W/t2.json" >/dev/null
}
wait_for 25 expired || fail "a 10 s ephemeral session outlived its TTL: $(head -c 400 "$W/t2.json")"
rows "$W/l3.json"
[[ $(row "$W/l3.json" "$TT") == null ]] || fail "$TT outlived its TTL"
echo "ok: a 10 s ephemeral session ends with its target"
