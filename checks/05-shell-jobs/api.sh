#!/usr/bin/env bash
# Gate 05: the session API. --dev's agent files, the token and the origin check on every route,
# the error envelope, open_key, open failures, GET, DELETE and the idle timer, request
# validation, the CLI's certificate and key, and what stays out of the log.
# - --dev writes dev-agent.json and dev-agent-key.pem, and every request carries a DPoP-bound
#   token and a fresh proof (lib.sh's auth_headers).
set -euo pipefail
source "$GATE_DIR/lib.sh"
OTHER_PID=""
trap 'if [[ -n $OTHER_PID ]]; then kill -TERM "$OTHER_PID" 2>/dev/null || true; fi; jobs_cleanup' EXIT
jobs_env

# --dev's agent files: both 0600, dev-agent.json names the startup line's
# url and the dev principal, and there is no dev-api.json.
f=$SALSA_STATE/dev-agent.json
for g in "$f" "$SALSA_STATE/dev-agent-key.pem"; do
  [[ $(stat -c %a "$g") == 600 ]] || fail "$g has mode $(stat -c %a "$g"), want 600"
done
jq -e --arg url "$SALSA_URL" '(keys == ["ca_file", "key_file", "principal", "url"]) and .url == $url
  and .principal == "dev"' "$f" >/dev/null || fail "dev-agent.json is $(cat "$f")"
[[ ! -e $SALSA_STATE/dev-api.json ]] || fail "salsa serve --dev wrote dev-api.json"

# Every route needs a DPoP-bound token (a Bearer token is refused), and a foreign Origin is refused
# first.
H0=sh-000000000000000000000000
J0=j-000000000000000000000000
for route in "GET /sessions" "POST /sessions" "DELETE /sessions/$H0" "POST /sessions/$H0/jobs" \
  "POST /sessions/$H0/jobs/$J0" "GET /no-such-route"; do
  read -r method path <<<"$route"
  AUTH=none api "$method" "$path" '{}'
  expect 401 unauthenticated false
  AUTH="Bearer $(printf '0%.0s' $(seq 64))" api "$method" "$path" '{}'
  expect 401 unauthenticated false
  ORIGIN=https://evil.example api "$method" "$path" '{}'
  expect 403 forbidden false
done
api GET /no-such-route
expect 404 not_found false
ORIGIN=$SALSA_URL api GET /sessions
expect 200

# open_key: 201, then 200 with the same handle; another target is refused.
api POST /sessions '{"target":"dev-ssh","open_key":"gate:a"}'
expect 201
jq -e '(keys == ["created", "handle", "idle_ttl_ms", "open_key", "target"]) and (.handle | test("^sh-[0-9a-f]{24}$"))
  and .target == "dev-ssh" and .open_key == "gate:a" and .idle_ttl_ms == 600000 and .created == true' \
  "$RESP" >/dev/null || fail "the new session is $(cat "$RESP")"
h1=$(jq -r .handle "$RESP")
api POST /sessions '{"target":"dev-ssh","open_key":"gate:a"}'
expect 200
jq -e --arg h "$h1" '.handle == $h and .created == false' "$RESP" >/dev/null ||
  fail "the same open_key gave $(cat "$RESP"), want $h1"
api POST /sessions '{"target":"closed-port","open_key":"gate:a"}'
expect 409 precondition_failed false

# Without a key, every open is a new session.
api POST /sessions '{"target":"dev-ssh"}'
expect 201
h2=$(jq -r .handle "$RESP")
[[ $h2 != "$h1" ]] && jq -e '.open_key == null' "$RESP" >/dev/null || fail "a keyless open gave $(cat "$RESP")"

# Concurrent opens with one key make one session. Each request has headers of its own, made first.
pids=()
for i in 1 2 3 4 5; do
  auth_headers POST "$API/sessions" "$W/concurrent-auth.$i"
done
for i in 1 2 3 4 5; do
  curl -sS -k -o "$W/concurrent.$i" -X POST -H "@$W/concurrent-auth.$i" \
    -H 'Content-Type: application/json' --data-binary '{"target":"dev-ssh","open_key":"gate:c"}' \
    "$API/sessions" &
  pids+=($!)
done
for p in "${pids[@]}"; do wait "$p" || fail "a concurrent open failed"; done
[[ $(jq -r .handle "$W"/concurrent.* | sort -u | wc -l) == 1 ]] || fail "concurrent opens with one open_key made several sessions"
h3=$(jq -r .handle "$W/concurrent.1")

# Open failures: the right codes, and no adapter left behind.
api POST /sessions '{"target":"no-such-target"}'
expect 404 not_found false
api POST /sessions '{"target":"dev-ssh-badpin"}'
expect 502 host_key_mismatch false
api POST /sessions '{"target":"closed-port"}'
expect 503 target_unavailable true
wait_for 3 adapters_are 3 || fail "$(adapters) adapters for 3 open sessions"

# The list, oldest first.
api GET /sessions
expect 200
jq -e --arg a "$h1" --arg b "$h2" --arg c "$h3" '(keys == ["sessions"]) and ([.sessions[].handle] == [$a, $b, $c])
  and all(.sessions[]; keys == ["handle", "idle_ttl_ms", "open_key", "target"])' "$RESP" >/dev/null ||
  fail "GET /sessions is $(cat "$RESP")"

# Validation, before anything happens.
api POST /sessions '{"target":"dev-ssh","bogus":1}'
expect 400 invalid_request false
api POST /sessions 'not json'
expect 400 invalid_request false
api POST /sessions '{"target":"dev-ssh","idle_ttl_ms":999}'
expect 400 invalid_request false
api POST /sessions '{"target":"dev-ssh","open_key":"has space"}'
expect 400 invalid_request false
# (tty: true is valid; a non-boolean tty is invalid.)
for body in '{}' '{"cmd":""}' '{"cmd":"true","tty":"yes"}' '{"cmd":"true","bogus":1}' \
  '{"cmd":"true","yield_ms":300001}' '{"cmd":"true","timeout_ms":999}' '{"cmd":"true","max_output_tokens":0}' \
  '{"cmd":"true","max_output_tokens":50001}' '{"cmd":"true","env":{"1X":"y"}}' '{"cmd":"true","shell":"bin/sh"}' \
  '{"cmd":"true","justification":"'"$(printf 'x%.0s' $(seq 1001))"'"}' 'nope'; do
  api POST "/sessions/$h1/jobs" "$body"
  expect 400 invalid_request false
done
head -c 300000 /dev/zero | tr '\0' a | jq -Rs '{cmd: .}' >"$W/big.json"
api POST "/sessions/$h1/jobs" "@$W/big.json"
expect 413 invalid_request false
api POST "/sessions/$h1/jobs/j-not-a-job" '{}'
expect 404 not_found false
api POST "/sessions/$h1/jobs/$J0" '{}'
expect 404 not_found false
api POST "/sessions/$h1/jobs" '{"cmd":"true"}'
expect 201
J=$(jq -r .job "$RESP")
api POST "/sessions/$h1/jobs/$J" '{"signal":"BOGUS"}'
expect 400 invalid_request false
api POST "/sessions/$h1/jobs/$J" '{"offset":-1}'
expect 400 invalid_request false

# DELETE: 204, its adapter goes, and the handle is gone. Its sibling is untouched.
api DELETE "/sessions/$h2"
expect 204
[[ ! -s $RESP ]] || fail "DELETE returned a body: $(cat "$RESP")"
wait_for 3 adapters_are 2 || fail "the deleted session's adapter is still running"
api POST "/sessions/$h2/jobs" '{"cmd":"true"}'
expect 410 session_expired false
api DELETE "/sessions/$h2"
expect 410 session_expired false
api POST "/sessions/$H0/jobs" '{"cmd":"true"}'
expect 410 session_expired false

# The idle timer: a session nobody uses suspends: its adapter stops and its handle stays. Its
# adapter is the one the supervisor's log names for it (written before the reply), not a count
# taken after the reply: the timer runs from the reply, so on a stalled machine a count could come
# after the session had rightly suspended. It must suspend no sooner than 1 s after it opened, and
# the next call resumes it on a new adapter.
api POST /sessions '{"target":"dev-ssh","idle_ttl_ms":1000}'
expect 201
h4=$(jq -r .handle "$RESP")
log=$SALSA_STATE/stderr
idle_opened() { grep -m1 "salsa_edge::agent: agent session open handle=$h4 " "$log"; }
wait_for 5 idle_opened >/dev/null || fail "the log has no open for $h4"
s4=$(idle_opened | sed -nE 's/.* session=(s-[0-9a-f]+) .*/\1/p')
pid4=$(grep -m1 "adapter started session=\"$s4\" " "$log" | sed -nE 's/.* pid=([0-9]+) .*/\1/p')
[[ -n $s4 && -n $pid4 ]] || fail "the new session has no adapter"
wait_for 4 adapters_are 2 || fail "an idle session's adapter outlived idle_ttl_ms"
! alive "$pid4" || fail "the idle session's adapter (pid $pid4) is still running"
idle_ended() { grep -m1 "agent{handle=$h4}: salsa_edge::agent: agent session idle for 1s; suspending it" "$log"; }
wait_for 2 idle_ended >/dev/null || fail "the log doesn't say $h4 suspended idle"
grep -q "adapter exited session=\"$s4\" " "$log" || fail "the log has no exit for $h4's adapter"
log_ns() { date -d "$(cut -d' ' -f1)" +%s%N; }
idle_ms=$((($(idle_ended | log_ns) - $(idle_opened | log_ns)) / 1000000))
((idle_ms >= 1000)) || fail "$h4 suspended $idle_ms ms after it opened, before its idle_ttl_ms of 1000"
api POST "/sessions/$h4/jobs" '{"cmd":"true"}'
expect 201
resumed4() { grep "agent session resumed" "$log" | grep -F "$h4" | grep -v "$s4" | grep -m1 -oE 'session=s-[0-9a-f]+'; }
wait_for 5 resumed4 >/dev/null || fail "the job on the suspended $h4 didn't resume it on a new session"

# The CLI: the session it shares, its key, and the server's certificate.
cli a exec dev-ssh -- true
want_rc a 0
api GET /sessions
jq -e '[.sessions[] | select(.open_key == "cli:dev-ssh" and .target == "dev-ssh")] | length == 1' "$RESP" >/dev/null ||
  fail "salsa exec didn't open its session with open_key cli:dev-ssh: $(cat "$RESP")"
cli b exec no-such-target -- true
want_rc b 125
grep -q '^salsa: not_found: ' "$W/b.err" || fail "an unknown target printed $(cat "$W/b.err")"
fake=$(mktemp -d "$W/fake.XXXXXX")
mkdir "$fake/tls"
cp "$SALSA_STATE/tls/cert.pem" "$fake/tls/"
cp "$SALSA_STATE/dev-agent.json" "$fake/"
"$SALSA_BIN" principal keygen "$fake/dev-agent-key.pem" >/dev/null || fail "salsa principal keygen failed"
cli c exec --state-dir "$fake" dev-ssh -- true
want_rc c 125
grep -q '^salsa: invalid_client: ' "$W/c.err" || fail "a key that isn't the dev principal's printed $(cat "$W/c.err")"
other=$(mktemp -d "$W/other.XXXXXX")
"$SALSA_BIN" serve --dev --listen 127.0.0.1:0 --state-dir "$other" --web-root "$REPO_ROOT/web/dist" \
  >"$other/stdout" 2>"$other/stderr" &
OTHER_PID=$!
wait_for 10 grep -q '"listening"' "$other/stdout" || fail "the second salsa serve didn't start"
cli d exec --url "$(head -n 1 "$other/stdout" | jq -r .url)" dev-ssh -- true
want_rc d 125
grep -qi certificate "$W/d.err" || fail "a server with another certificate printed $(cat "$W/d.err")"

# The log never holds an access token or an env value.
secret="salsa-gate-env-$RANDOM$RANDOM"
cli e exec --env "SALSA_GATE_VALUE=$secret" dev-ssh -- true
want_rc e 0
[[ -s $W/tokens ]] || fail "no access tokens were collected to look for"
if grep -qF -e "$secret" "$SALSA_STATE/stderr" || grep -qF -f "$W/tokens" "$SALSA_STATE/stderr"; then
  fail "the server's log holds an access token or an env value"
fi
echo ok
