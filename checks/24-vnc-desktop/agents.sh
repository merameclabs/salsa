#!/usr/bin/env bash
# Gate 24: agents open vnc targets, and a desktop session runs no jobs. `salsa exec dev-vnc -- true`
# exits 125 with `dev-vnc is a vnc target: jobs and files need an ssh target` and leaves no session
# open; POST /sessions on dev-vnc is 201, its jobs are 400 invalid_request with that message, not
# retryable, and DELETE closes it. An ssh target on the same server still opens, and so does
# dev-vnc for a person.
set -euo pipefail
source "$REPO_ROOT/checks/24-vnc-desktop/lib.sh"
trap cleanup24 EXIT

vnc_start A
jobs_env "$(vnc_toml dev-vnc "$A_PORT")"

REFUSAL='dev-vnc is a vnc target: jobs and files need an ssh target'
cli exec exec dev-vnc -- true
want_rc exec 125
grep -qxF "salsa: invalid_request: $REFUSAL" "$W/exec.err" ||
  fail "salsa exec dev-vnc: stderr '$(cat "$W/exec.err")', want 'salsa: invalid_request: $REFUSAL'"
api GET /sessions
expect 200
jq -e '[.sessions[] | select(.open_key == "cli:dev-vnc")] == []' "$RESP" >/dev/null ||
  fail "salsa exec left its desktop session open: $(head -c 400 "$RESP")"

api POST /sessions '{"target":"dev-vnc"}'
expect 201
H=$(jq -r .handle "$RESP")
api POST "/sessions/$H/jobs" '{"cmd":"true"}'
expect 400 invalid_request false
jq -e --arg m "$REFUSAL" '.error.message == $m' "$RESP" >/dev/null || fail "a job on dev-vnc: $(head -c 400 "$RESP")"
api DELETE "/sessions/$H"
expect 204

api POST /sessions '{"target":"dev-ssh"}'
expect 201
desktop person dev-vnc
[[ $RC == 0 ]] || fail "the probe exited $RC: $(tail -c 400 "$W/person.err")"
jq -e '.frames >= 1 and .closed == "client_closed"' "$W/person.json" >/dev/null ||
  fail "a person's desktop session on dev-vnc: $(cat "$W/person.json") $(tail -c 400 "$W/person.err")"
echo ok
