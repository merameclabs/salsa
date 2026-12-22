#!/usr/bin/env bash
# The access sweep, black-box in login mode with a test IdP and step-up off: a role taken from a
# person or from a target, or a removed target, ends the running sessions it alone allowed, a
# person's and an agent's; the others go on.
# - alice (ops) holds a terminal on dev-ssh, bob (lab) one on lab-ssh, and the principal ci (ops) an
#   agent session on dev-ssh over REST.
# - dave (admin) sets alice's roles to none: her connection gets Closed access_revoked; bob's and
#   ci's go on.
# - dave takes lab from lab-ssh: bob's connection gets Closed access_revoked.
# - dave deletes dev-ssh: ci's next call on its handle is 410 session_expired, saying its access was
#   revoked.
# - The audit log has session.closed access_revoked for alice's and bob's, and target_removed for
#   ci's. Each end is waited for
#   with a deadline, and its time is printed (the sweep passes each second).
set -euo pipefail
source "$REPO_ROOT/checks/16-terminal-recording-and-playback/lib.sh"
trap cleanup16 EXIT
SO=(-H 'Sec-Fetch-Site: same-origin')
JSONH=(-H 'Content-Type: application/json')

as() { # WHO METHOD PATH [CURL ARGS...]: the operation at /api/v1PATH with WHO's sign-in
  local who=$1 m=$2 p=$3
  shift 3
  req "$m" "/api/v1$p" -b "$W/$who.jar" "${SO[@]}" "$@"
}
want() { # STATUS
  [[ $HTTP_STATUS == "$1" ]] || fail "$LAST answered $HTTP_STATUS, want $1: $(head -c 400 "$RESP")"
}
closed() { # WHO: WHO's connection got Closed access_revoked
  jq -e 'select(.type == "Closed") | .reason == "access_revoked"' "$W/$1/events.jsonl" >/dev/null 2>&1
}
holds() { # WHO: WHO's connection got no Closed, and its probe runs
  ! grep -q '"Closed"' "$W/$1/events.jsonl" && alive "${PROBES[$1]}"
}
ci_gone() { # ci's next call on its handle is refused, saying why
  hdrs ci-run "$W/ci.json" POST "$S/$HANDLE/jobs"
  call ci-run POST "$S/$HANDLE/jobs" "$H" "${JSONH[@]}" --data-binary '{"cmd":"true","login":false}'
  [[ $HTTP_STATUS == 410 ]]
}
ended_in() { # WHAT T0: prints how long WHAT took to end since T0
  echo "ok: $1 ended $(mono_since "$2") ms after the change"
}

PORT=$(held_port)
PUBLIC=https://localhost:$PORT
STATE=$W/login
idp_start
login_config "$W/salsa.toml" "$(printf '[admin]\nstep_up = false')"
sshd_start
add_target dev-ssh ops
add_target lab-ssh lab
for g in "alice ops" "bob lab" "dave admin"; do
  read -r who role <<<"$g"
  tcli "grant-$who" user grant "$who@example.test" "$role"
  want_rc "grant-$who" 0
done
login_start "$W/salsa.toml"
URL=$PUBLIC
CA=$STATE/tls/cert.pem
principal ci ops
for who in alice bob dave; do sign_in "$W/$who.jar" "$who@example.test"; done
as alice GET /me
ALICE=$(jq -r .id "$RESP")
[[ $ALICE == u-* ]] || fail "me didn't name alice: $(head -c 300 "$RESP")"

# alice's and bob's terminals, each held until the server closes it.
declare -A PROBES SIDS
for g in "alice dev-ssh" "bob lab-ssh"; do
  read -r who target <<<"$g"
  _steps "$W/$who" '{"wait_prompt": true}' '{"wait_closed": true, "timeout_ms": 120000}'
  probe "$W/$who.jar" --target "$target" --script "$W/$who/script.jsonl" --out "$W/$who" \
    >"$W/$who/probe.out" 2>"$W/$who/probe.err" </dev/null &
  PROBES[$who]=$!
  BGS+=("${PROBES[$who]}")
done
# ci's agent session.
S=$URL/api/v1/sessions
hdrs ci-open "$W/ci.json" POST "$S"
call ci-open POST "$S" "$H" "${JSONH[@]}" --data-binary '{"target":"dev-ssh"}'
[[ $HTTP_STATUS == 201 ]] || fail "ci's open answered $HTTP_STATUS: $(head -c 300 "$W/ci-open.body")"
HANDLE=$(jq -r .handle "$W/ci-open.body")
for who in alice bob; do
  until_ok 15 jq -e .session_id "$W/$who/session.json" >/dev/null 2>&1 ||
    fail "$who's session didn't open within 15 s: $(tail -c 600 "$W/$who/probe.err")"
  SIDS[$who]=$(jq -r .session_id "$W/$who/session.json")
done

# --- A role taken from a person ------------------------------------------------------------------------------
T0=$(mono_ms)
as dave PUT "/admin/users/$ALICE" "${JSONH[@]}" -H 'If-Match: *' --data-binary '{"roles": [], "disabled": false}'
want 200
until_ok 10 closed alice || fail "alice's connection didn't get Closed access_revoked within 10 s: $(tail -c 400 "$W/alice/events.jsonl")"
ended_in "alice's terminal, her role taken" "$T0"
holds bob || fail "bob's session ended with alice's: $(tail -c 400 "$W/bob/events.jsonl")"
hdrs ci-alive "$W/ci.json" POST "$S/$HANDLE/jobs"
call ci-alive POST "$S/$HANDLE/jobs" "$H" "${JSONH[@]}" --data-binary '{"cmd":"true","login":false}'
[[ $HTTP_STATUS == 201 ]] || fail "ci's session ended with alice's: $HTTP_STATUS $(head -c 300 "$W/ci-alive.body")"

# --- A role taken from a target ------------------------------------------------------------------------------
as dave GET /admin/targets/lab-ssh
want 200
TAG=$(jq -r .etag "$RESP")
jq -c '.settings | .roles = []' "$RESP" >"$W/lab-ssh.json"
T0=$(mono_ms)
as dave PUT /admin/targets/lab-ssh "${JSONH[@]}" -H "If-Match: $TAG" --data-binary "@$W/lab-ssh.json"
want 200
until_ok 10 closed bob || fail "bob's connection didn't get Closed access_revoked within 10 s: $(tail -c 400 "$W/bob/events.jsonl")"
ended_in "bob's terminal, lab taken from lab-ssh" "$T0"

# --- A removed target ----------------------------------------------------------------------------------------
T0=$(mono_ms)
as dave DELETE /admin/targets/dev-ssh -H 'If-Match: *'
want 204
until_ok 10 ci_gone || fail "ci's session on dev-ssh still answers 10 s after its removal: $HTTP_STATUS"
ended_in "ci's agent session, dev-ssh removed" "$T0"
api_error ci-run session_expired
jq -e '.error.message | test("access was revoked")' "$W/ci-run.body" >/dev/null ||
  fail "ci's refusal doesn't say why: $(head -c 300 "$W/ci-run.body")"

# --- The audit log -------------------------------------------------------------------------------------------
reasons() { # session.closed access_revoked: alice's and bob's; target_removed: ci's
  tcli audit audit list --json --limit 0
  jq -e --arg a "${SIDS[alice]}" --arg b "${SIDS[bob]}" '[.entries[]
      | select(.action == "session.closed" and .detail.reason == "access_revoked") | .subject] as $s
    | [.entries[] | select(.action == "session.closed" and .detail.reason == "target_removed")] as $r
    | ($s | index($a)) != null and ($s | index($b)) != null and ($s | length) == 2 and ($r | length) == 1' \
    "$W/audit.out" >/dev/null
}
until_ok 10 reasons || fail "the audit log's session.closed: $(jq -c '[.entries[] | select(.action == "session.closed")]' "$W/audit.out")"
echo "ok: a role taken from a person or a target ended the sessions it allowed, audited as access_revoked, and a removed target's, as target_removed"
