#!/usr/bin/env bash
# shellcheck disable=SC2154  # NAME_PORT, NAME_LOG and the like come from the helpers' printf -v
# Gate 48: `salsa sandbox add|remove`, black-box, as --dev's agent, with
# [sandboxes] for localhost. A vnc sandbox is gate 30's fake desktop behind websockify and a
# `testenv wsproxy` that wants the header x-sbx-token; an ssh one is the test sshd over tcp://.
# - add reads the token from stdin (the command's argv, while it waits on stdin, lacks it), prints
#   the API's body with --json; MCP opens the sandbox through the front with the header; add again
#   says replaced.
# - --header NAME=VALUE, too few lines, too many, a value with a tab: exit 2, nothing registered,
#   the value in no message.
# - Without --header and --password stdin isn't read; an ssh sandbox prints its principal and the
#   user CA.
# - remove: exit 0 and no output, then exit 125 and `salsa: not_found:`.
# - The token is in no output, log, audit entry or salsa.db (gate 47's `nowhere`).
set -euo pipefail
source "$REPO_ROOT/checks/48-vendor-computer-use-adapters-and/lib.sh"
trap cleanup48 EXIT

TOKEN=$(head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n')
sshd_start
sshd_allow sbx-ssh
fake_start fake
websockify_start ws "$fake_PORT"
wsproxy_start front --to "127.0.0.1:$ws_PORT" --require-header "x-sbx-token=$TOKEN"
ws_env "$(sandboxes_toml)"
URL="wss://localhost:$front_PORT/websockify"
SB=("$SALSA_BIN" sandbox)
AF=(--agent-file "$AGENT_FILE")

run() { # NAME CMD...: stdout in $W/NAME.out, stderr in $W/NAME.err, status in RC, stdin /dev/null
  local name=$1
  shift
  RC=0
  "$@" >"$W/$name.out" 2>"$W/$name.err" </dev/null || RC=$?
}
registered() { # NAME: true when target list has it
  "$SALSA_BIN" target list --json --state-dir "$SALSA_STATE" | jq -e --arg n "$1" 'any(.targets[]; .name == $n)' >/dev/null
}
clean() { # NAME: the command's outputs lack the token
  if grep -qF -- "$TOKEN" "$W/$1.out" "$W/$1.err"; then fail "salsa sandbox $1 printed the token"; fi
}

# (1) The token from stdin; argv without it while the command waits.
mkfifo "$W/in"
"${SB[@]}" add sbx-cli --kind vnc --url "$URL" --cert-sha256 "$front_PIN" --header x-sbx-token "${AF[@]}" --json \
  <"$W/in" >"$W/add.out" 2>"$W/add.err" &
pid=$!
exec 7>"$W/in"
wait_for 10 test -r "/proc/$pid/cmdline" || fail "salsa sandbox add didn't start"
sleep 0.5
if tr '\0' ' ' <"/proc/$pid/cmdline" | grep -qF -- "$TOKEN"; then fail "the token is in salsa sandbox add's argv"; fi
alive "$pid" || fail "salsa sandbox add exited before stdin had its line: $(cat "$W/add.err")"
printf '%s\n' "$TOKEN" >&7
exec 7>&-
rc=0
wait "$pid" || rc=$?
[[ $rc == 0 ]] || fail "salsa sandbox add exited $rc: $(cat "$W/add.err")"
clean add
jq -e --arg u "$URL" '(keys | sort) == ["expires_at", "kind", "name", "principal", "url", "user_ca"]
  and .name == "sbx-cli" and .kind == "vnc" and .url == $u and .principal == null and .user_ca == null
  and (.expires_at | test("^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:]{8}Z$"))' "$W/add.out" >/dev/null ||
  fail "salsa sandbox add --json printed: $(head -c 400 "$W/add.out")"
registered sbx-cli || fail "target list has no sbx-cli"
echo "ok: registered with the token from stdin, never in argv"

# (2) Opened over MCP through the front, with the header.
dj open1 call session_open '{"target": "sbx-cli", "open_key": "cli-1"}'
jq -e '.is_error == false and (.images | length) >= 1' "$W/open1.json" >/dev/null ||
  fail "session_open on sbx-cli: $(head -c 400 "$W/open1.json")"
wslog front 'any(.[]; .status == 101 and (.headers | index("x-sbx-token")))' ||
  fail "the front saw no upgrade with x-sbx-token"
echo "ok: the sandbox opens through its front"

# (3) Again: replaced.
run replace bash -c 'printf "%s\n" "$1" | "${@:2}"' _ "$TOKEN" "${SB[@]}" add sbx-cli --kind vnc --url "$URL" \
  --cert-sha256 "$front_PIN" --header x-sbx-token "${AF[@]}"
[[ $RC == 0 ]] || fail "add again exited $RC: $(cat "$W/replace.err")"
grep -q '^replaced sbx-cli: vnc at ' "$W/replace.out" || fail "add again printed: $(head -c 300 "$W/replace.out")"
clean replace
echo "ok: the same name again is replaced"

# (4) Refusals: exit 2, nothing registered, no value quoted.
want_exit2() { # NAME LINES ARGS...: runs add with LINES on stdin
  local name=$1 lines=$2
  shift 2
  run "$name" bash -c 'printf "%b" "$1" | "${@:2}"' _ "$lines" "${SB[@]}" add "$@" "${AF[@]}"
  [[ $RC == 2 ]] || fail "$name: exit $RC, want 2: $(cat "$W/$name.err")"
  clean "$name"
}
want_exit2 bad1 "" sbx-bad1 --kind vnc --url "$URL" --header "x-sbx-token=$TOKEN"
grep -qi 'stdin' "$W/bad1.err" || fail "--header NAME=VALUE's message doesn't say the value comes from stdin: $(cat "$W/bad1.err")"
want_exit2 bad2 "$TOKEN\n" sbx-bad2 --kind vnc --url "$URL" --header x-a --header x-b
want_exit2 bad3 "$TOKEN\n$TOKEN\n$TOKEN\n" sbx-bad3 --kind vnc --url "$URL" --header x-a
want_exit2 bad4 "a\tb\n" sbx-bad4 --kind vnc --url "$URL" --header x-a
want_exit2 bad5 "$TOKEN\n" sbx-bad5 --kind vnc --url "$URL" --header Host
for n in sbx-bad1 sbx-bad2 sbx-bad3 sbx-bad4 sbx-bad5; do
  if registered "$n"; then fail "a refused add registered $n"; fi
done
echo "ok: values on the command line, wrong line counts, bad values and reserved names exit 2"

# (5) No stdin read without --header and --password; an ssh sandbox's two lines.
rc=0
timeout 20 "${SB[@]}" add sbx-ssh --kind ssh --url "tcp://127.0.0.1:$SSHD_PORT" --user "$SSHD_USER" \
  --host-key-sha256 "$SSHD_HOSTKEY" "${AF[@]}" < <(sleep 60) >"$W/ssh.out" 2>"$W/ssh.err" || rc=$?
[[ $rc == 0 ]] || fail "add sbx-ssh exited $rc (124: it read stdin): $(cat "$W/ssh.err")"
grep -q '^registered sbx-ssh: ssh at tcp://127.0.0.1:' "$W/ssh.out" || fail "add sbx-ssh printed: $(cat "$W/ssh.out")"
grep -qx "principal: sbx-ssh/$SSHD_USER" "$W/ssh.out" || fail "no principal line: $(cat "$W/ssh.out")"
# The key's type and base64 (salsa ca show adds the comment salsa-user-ca; the API's user_ca has
# none).
ca=$("$SALSA_BIN" ca show --state-dir "$SALSA_STATE" 2>/dev/null | head -1 | cut -d' ' -f1,2)
grep -qxF "user CA: $ca" "$W/ssh.out" || fail "no user CA line matching salsa ca show ($ca): $(cat "$W/ssh.out")"
echo "ok: no stdin read without values; the ssh sandbox's principal and CA"

# (6) remove.
run rm1 "${SB[@]}" remove sbx-cli "${AF[@]}"
[[ $RC == 0 && ! -s $W/rm1.out ]] || fail "remove: exit $RC, output $(cat "$W/rm1.out" "$W/rm1.err")"
if registered sbx-cli; then fail "sbx-cli is still listed after remove"; fi
run rm2 "${SB[@]}" remove sbx-cli "${AF[@]}"
[[ $RC == 125 ]] || fail "remove again: exit $RC, want 125"
grep -q '^salsa: not_found:' "$W/rm2.err" || fail "remove again said: $(cat "$W/rm2.err")"
echo "ok: remove, then not_found"

nowhere "$TOKEN"
echo "ok: the token is in no log, audit entry or salsa.db"
