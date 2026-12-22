#!/usr/bin/env bash
# Gate 13: the agent API in login mode, end to end.
# - salsa exec, job and fs as a service principal, through an agent file named by
#   SALSA_AGENT_FILE and by --agent-file; `agent session open` names the principal; roles: lab-ssh
#   is not_found for ops, and works for lab.
# - salsa mcp --agent-file (mcp_agents.py): server/discover, session_open and shell_run; another
#   principal's handle is session_expired; one open_key from two principals makes two sessions; a
#   target outside the roles is not_found; an unregistered key is -32600.
# - REST: one open_key from two principals makes two sessions; GET /sessions lists only one's
#   own; another principal's handle is session_expired for jobs, fs and DELETE.
# - The CLI's errors: an unregistered key (invalid_client), a key file open to others, and an agent
#   file with an unknown member.
set -euo pipefail
source "$REPO_ROOT/checks/13-service-principals-and-dpop/lib.sh"
trap login_cleanup EXIT
export W REPO_ROOT SALSA_BIN

login_mode
principal ci ops
CI=$SP
principal ci2 ops
principal labbot lab
tcli k-stranger principal keygen "$W/stranger.pem"
want_rc k-stranger 0
agent_file "$W/stranger.json" "$URL" ci "$W/stranger.pem" "$CA"

# salsa exec, through SALSA_AGENT_FILE and through --agent-file.
acli e1 "$W/ci.json" exec dev-ssh -- 'echo hi; exit 3'
want_rc e1 3
[[ $(cat "$W/e1.out") == hi ]] || fail "salsa exec printed $(head -c 200 "$W/e1.out")"
RC=0
"$SALSA_BIN" exec --agent-file "$W/ci.json" dev-ssh -- true >"$W/e2.out" 2>"$W/e2.err" </dev/null || RC=$?
want_rc e2 0
log_has 'agent session open' 'target="?dev-ssh"?( |$)' "principal=\"?$CI\"?( |\$)" ||
  fail "no 'agent session open' log line with target dev-ssh and principal $CI"

# Roles.
acli e3 "$W/ci.json" exec lab-ssh -- true
want_rc e3 125
grep -q '^salsa: not_found: ' "$W/e3.err" || fail "ci on lab-ssh printed $(cat "$W/e3.err")"
acli e4 "$W/labbot.json" exec lab-ssh -- true
want_rc e4 0

# salsa job and salsa fs.
acli j1 "$W/ci.json" exec --yield-ms 300 dev-ssh -- 'sleep 1; echo done'
want_rc j1 75
ref=$(grep -o 'dev-ssh:j-[0-9a-f]\{24\}' "$W/j1.err" | head -n 1)
[[ -n $ref ]] || fail "salsa exec printed no job ref: $(cat "$W/j1.err")"
acli j2 "$W/ci.json" job "$ref" --offset 0 --yield-ms 10000
want_rc j2 0
grep -qx 'done' "$W/j2.out" || fail "salsa job printed $(head -c 200 "$W/j2.out")"
printf 'fs-ok\n' >"$W/f.txt"
acli f1 "$W/ci.json" fs read "dev-ssh:$W/f.txt"
want_rc f1 0
grep -qx fs-ok "$W/f1.out" || fail "salsa fs read printed $(head -c 200 "$W/f1.out")"

# salsa mcp.
python3 -I "$GATE_DIR/mcp_agents.py" login "$W/ci.json" "$W/ci2.json" "$W/labbot.json" \
  "$W/stranger.json" || fail "the salsa mcp probes failed"

# REST: one open_key, two principals, two sessions; each lists its own; the other's handle is gone.
S=$URL/api/v1/sessions
json=(-H 'Content-Type: application/json')
hdrs o1 "$W/ci.json" POST "$S"
call o1 POST "$S" "$H" "${json[@]}" --data-binary '{"target":"dev-ssh","open_key":"gate-rest"}'
[[ $HTTP_STATUS == 201 ]] || fail "ci's open answered $HTTP_STATUS: $(head -c 300 "$W/o1.body")"
H1=$(jq -r .handle "$W/o1.body")
hdrs o2 "$W/ci2.json" POST "$S"
call o2 POST "$S" "$H" "${json[@]}" --data-binary '{"target":"dev-ssh","open_key":"gate-rest"}'
[[ $HTTP_STATUS == 201 ]] || fail "ci2's open with ci's open_key answered $HTTP_STATUS: $(head -c 300 "$W/o2.body")"
H2=$(jq -r .handle "$W/o2.body")
[[ $H1 != "$H2" ]] || fail "one open_key from two principals gave one handle"
hdrs ls "$W/ci.json" GET "$S"
call ls GET "$S" "$H"
jq -e --arg a "$H1" --arg b "$H2" '[.sessions[].handle] | (index($a) != null) and (index($b) == null)' "$W/ls.body" \
  >/dev/null || fail "ci's GET /sessions: $(head -c 400 "$W/ls.body")"
for op in "jobs {\"cmd\":\"echo stolen\"}" "fs/read {\"path\":\"/etc/hostname\"}"; do
  read -r path body <<<"$op"
  hdrs x "$W/ci2.json" POST "$S/$H1/$path"
  call x POST "$S/$H1/$path" "$H" "${json[@]}" --data-binary "$body"
  [[ $HTTP_STATUS == 410 ]] || fail "ci2 on ci's handle ($path) answered $HTTP_STATUS, want 410"
  api_error x session_expired
done
hdrs xd "$W/ci2.json" DELETE "$S/$H1"
call xd DELETE "$S/$H1" "$H"
[[ $HTTP_STATUS == 410 ]] || fail "ci2's DELETE of ci's handle answered $HTTP_STATUS, want 410"
api_error xd session_expired
hdrs own "$W/ci.json" POST "$S/$H1/jobs"
call own POST "$S/$H1/jobs" "$H" "${json[@]}" --data-binary '{"cmd":"true","login":false}'
[[ $HTTP_STATUS == 201 ]] || fail "ci on its own handle answered $HTTP_STATUS: $(head -c 300 "$W/own.body")"

# The CLI's errors.
acli s1 "$W/stranger.json" exec dev-ssh -- true
want_rc s1 125
grep -q '^salsa: invalid_client: ' "$W/s1.err" || fail "an unregistered key printed $(cat "$W/s1.err")"
cp -p "$W/ci.pem" "$W/open.pem"
chmod 644 "$W/open.pem"
agent_file "$W/open.json" "$URL" ci "$W/open.pem" "$CA"
acli s2 "$W/open.json" exec dev-ssh -- true
want_rc s2 125
grep -q '^salsa: .*readable or writable by others' "$W/s2.err" || fail "a 0644 key printed $(cat "$W/s2.err")"
jq '. + {extra: 1}' "$W/ci.json" >"$W/extra.json"
acli s3 "$W/extra.json" exec dev-ssh -- true
want_rc s3 125
grep -q '^salsa: reading ' "$W/s3.err" || fail "an agent file with an unknown member printed $(cat "$W/s3.err")"
echo ok
