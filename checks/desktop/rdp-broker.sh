#!/usr/bin/env bash
# An RDS broker's redirect, black-box: an agent's session on a target that is a farm's broker
# (salsa-dev testenv rdp-broker, which takes the login and redirects by FQDN to localhost) opens on
# the session host the target lists (FreeRDP's shadow server), through the dialer, with the host's
# own pin, and its picture is the host's. A redirect that isn't to a listed host by its FQDN fails
# closed before anything of the login reaches a host: a target that lists no session hosts
# (target_unsupported), a host not listed (target_denied), a listed host whose certificate isn't its
# pin (certificate_mismatch), a broker that names an address alone (target_unsupported), and a
# second redirect, from a session host that is itself a broker (target_protocol). The broker logs
# each connection's clientName, which is the session's code (the first 15 characters of its id), and
# its cluster data: a broker target's first connection says it follows redirects, a target without
# session hosts sends none, and the followed one names the session the broker chose.
set -euo pipefail
source "$REPO_ROOT/checks/30-agent-desktops-observe-and-act/lib.sh"
trap cleanup30 EXIT

broker_start() { # NAME ARGS...: sets NAME_PORT NAME_CERT NAME_LOG
  local name=$1 out pid i
  shift
  out="$W/broker-$name.json"
  "$DEV" testenv rdp-broker --json --password-file "$W/rdp.pw" --user "$R_USER" "$@" >"$out" 2>"$out.err" &
  pid=$!
  RDP_ENVS+=("$pid")
  for ((i = 0; i < 1000; i++)); do # up to 10 s
    jq -e .port "$out" >/dev/null 2>&1 && break
    alive "$pid" || fail "salsa-dev testenv rdp-broker exited early: $(tail -c 400 "$out.err")"
    sleep 0.01
  done
  jq -e '.port and (.cert_sha256 | test("^[0-9a-f]{64}$")) and .log_file' "$out" >/dev/null 2>&1 ||
    fail "testenv rdp-broker printed no complete JSON within 10 s: $(head -c 400 "$out")"
  printf -v "${name}_PORT" '%s' "$(jq -r .port "$out")"
  printf -v "${name}_CERT" '%s' "$(jq -r .cert_sha256 "$out")"
  printf -v "${name}_LOG" '%s' "$(jq -r .log_file "$out")"
}

broker_toml() { # NAME PORT CERT [SESSION_HOST...]
  local name=$1 port=$2 cert=$3 hosts=""
  shift 3
  rdp_toml "$name" "$port" "$cert" rdp-pw "$R_USER" | sed '/^$/d'
  if [[ $# -gt 0 ]]; then
    hosts=$(printf '"%s", ' "$@")
    printf 'session_hosts = [%s]\n' "${hosts%, }"
  fi
  printf '\n'
}

broker_lines() { # LOG N: waits up to 5 s for the broker's line for each of N connections
  local i
  for ((i = 0; i < 500; i++)); do # the line is written once the client closed
    [[ $(wc -l <"$1") -ge $2 ]] && return 0
    sleep 0.01
  done
  fail "$1 has $(wc -l <"$1") lines, not $2, after 5 s: $(head -c 1200 "$1")"
}

rdp_start R
printf '%s\n' "$R_PASSWORD" >"$W/rdp.pw"
broker_start B --to-fqdn localhost
broker_start N
WRONG=$(printf '%064d' 0)
desk_env "$(broker_toml farm "$B_PORT" "$B_CERT" "localhost:$R_PORT=$R_CERT")
$(broker_toml plain "$B_PORT" "$B_CERT")
$(broker_toml stray "$B_PORT" "$B_CERT" "rdsh1.corp.example:$R_PORT=$R_CERT")
$(broker_toml pinned "$B_PORT" "$B_CERT" "localhost:$R_PORT=$WRONG")
$(broker_toml noname "$N_PORT" "$N_CERT" "localhost:$R_PORT=$R_CERT")
$(broker_toml twice "$B_PORT" "$B_CERT" "localhost:$B_PORT=$B_CERT")"
secret_for rdp-pw "$R_PASSWORD" farm plain stray pinned noname twice

# The farm: the session opens on the session host, and its picture is the shadow server's.
dj farm call session_open '{"target":"farm","open_key":"farm-1"}'
jq -e '.is_error == false and (.images | length) == 1' "$W/farm.json" >/dev/null ||
  fail "the farm's session didn't open: $(head -c 800 "$W/farm.json")"
H=$(jq -r .sc.handle "$W/farm.json")
SID=$(sid_of "$H")
grep "rdp redirected" "$SALSA_STATE/stderr" | grep -q "session=$SID .*host=localhost:$R_PORT" ||
  fail "no 'rdp redirected' line for $SID names localhost:$R_PORT: $(grep 'rdp redirected' "$SALSA_STATE/stderr" | head -c 600)"
# The broker's one line so far is the farm session's: it redirected it, and the session's code
# was its clientName, with the cluster data of a client that follows redirects.
CODE=${SID:0:15}
broker_lines "$B_LOG" 1
[[ $SID == s-* && ${#SID} -gt 15 ]] || fail "the session's id isn't s- and hex: $SID"
jq -se --arg code "$CODE" 'length == 1 and (.[0] | .redirected == true and .client_name == $code
  and .redirection_supported == true and .redirected_session_id == null)' "$B_LOG" >/dev/null ||
  fail "the broker's line for $SID (clientName $CODE): $(head -c 600 "$B_LOG")"
# The session's code finds it in Salsa: Live sessions' search, the audit log's subject (in
# capitals too, as a Windows log may show it) and the recordings' search.
api GET "/live-sessions?q=$CODE"
expect 200
jq -e --arg sid "$SID" '[.items[].id] == [$sid]' "$RESP" >/dev/null ||
  fail "Live sessions' search for the code $CODE: $(head -c 600 "$RESP")"
api GET "/audit?subject=${CODE^^}"
expect 200
jq -e --arg sid "$SID" '(.items | length) >= 1 and all(.items[]; .subject == $sid)
  and any(.items[]; .action == "session.opened")' "$RESP" >/dev/null ||
  fail "the audit log's subject ${CODE^^}: $(head -c 600 "$RESP")"
api GET "/recordings?q=$CODE"
expect 200
jq -e --arg sid "$SID" '[.items[].id] == [$sid]' "$RESP" >/dev/null ||
  fail "the recordings' search for the code $CODE: $(head -c 600 "$RESP")"
dev_stats "$SID" "$W/farm-stats.json"
jq -e '.login.mechanism == "ntlm"' "$W/farm-stats.json" >/dev/null ||
  fail "the farm session's login: $(jq -c .login "$W/farm-stats.json")"
dj farm-close call session_close "{\"handle\":\"$H\"}"
# A person's session too: its channels (sound, display control) made again for the host.
desktop person farm
[[ $RC == 0 ]] || fail "a person's farm session: the probe exited $RC: $(tail -c 600 "$W/person.err")"
jq -e '.error == null and .frames >= 1 and .closed == "client_closed"' "$W/person.json" >/dev/null ||
  fail "a person's farm session: $(head -c 800 "$W/person.json") $(tail -c 400 "$W/person.err")"
[[ $(grep -c "rdp redirected" "$SALSA_STATE/stderr") == 2 ]] ||
  fail "two sessions, but $(grep -c 'rdp redirected' "$SALSA_STATE/stderr") redirects"
echo "ok: the broker's redirect is followed to its listed session host, by FQDN, with the host's pin"

# Each refusal names its cause: the agent's answer, the server's log, a person's page (the open's
# code with its word, which the page words: never the broker's address, pin or NLA), and Test
# connection (the broker reached, trusted and signed in to; `why`, the cause after it).
refused() { # TARGET CODE TEXT SWP_CODE WHY
  desk call session_open "{\"target\":\"$1\",\"open_key\":\"$1-1\"}" >"$W/$1.json" 2>"$W/$1.err" || true
  jq -e --arg c "$2" --arg t "$3" '.is_error == true and .sc.code == $c and (.sc.message | contains($t))' \
    "$W/$1.json" >/dev/null ||
    fail "$1: wanted $2 saying \"$3\", got $(head -c 800 "$W/$1.json") $(tail -c 300 "$W/$1.err")"
  grep -F -- "$3" "$SALSA_STATE/stderr" >/dev/null ||
    fail "$1: salsa serve's log doesn't say \"$3\""
  desktop "person-$1" "$1"
  jq -e --arg c "$4" --arg w "$5" '.error == $c and .error_message == $w' "$W/person-$1.json" >/dev/null ||
    fail "$1: a person's open wanted $4 with $5, got $(head -c 600 "$W/person-$1.json") $(tail -c 300 "$W/person-$1.err")"
  api POST "/admin/targets/$1/test"
  expect 200
  jq -e --arg c "$4" --arg w "$5" '.ok == false and .code == $c and .why == $w
    and .reach == "passed" and .trust == "passed" and .sign_in == "passed"' "$RESP" >/dev/null ||
    fail "$1: Test connection wanted $4 with $5 after the broker passed, got $(head -c 600 "$RESP")"
}
refused plain internal "the target lists no session hosts" target_unsupported no_session_hosts
refused stray target_denied "redirected the session to localhost, which isn't one of the target's session hosts" \
  target_denied unlisted_session_host
# An agent is told the session host's pin is wrong, not the target's (the broker's, which is right).
refused pinned host_key_mismatch "the session host localhost's certificate isn't its pin" \
  certificate_mismatch session_host_pin
refused noname internal "without its FQDN" target_unsupported unnamed_session_host
refused twice internal "the session host localhost redirected the session again: Salsa follows one redirect" \
  target_protocol redirected_again
# The second redirect came from the session host's connection, which named the broker's session.
# Seventeen connections reached broker B: the farm's two sessions, then plain, stray and pinned
# three times each (an agent, a person, a test) and twice's two three times.
broker_lines "$B_LOG" 17
jq -se 'map(select(.redirected_session_id == 7)) | length == 3' "$B_LOG" >/dev/null ||
  fail "no connection to the broker named the redirected session 7: $(head -c 1200 "$B_LOG")"
# A target without session hosts sends no cluster data, as before brokers; every session's
# clientName is a session's code.
jq -se 'map(select(.redirection_supported == false)) | length == 3' "$B_LOG" >/dev/null ||
  fail "the plain target's connection said it follows redirects: $(head -c 1200 "$B_LOG")"
jq -se 'all(.client_name | test("^s-[0-9a-f]{13}$"))' "$B_LOG" >/dev/null ||
  fail "a clientName isn't a session's code: $(head -c 1200 "$B_LOG")"
echo "ok: a redirect to a host not listed, by address, to a pin that doesn't match, or a second one fails closed"
