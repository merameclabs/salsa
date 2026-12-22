#!/usr/bin/env bash
# The Salsa client's shell, black-box: an ssh target reached through a client target's Salsa client,
# which relays the computer's own sshd (here the test sshd, `--ssh 127.0.0.1:PORT`) over the link
# that carries its desktop (`--vnc test-pattern`).
# - `salsa target add NAME --client-of TARGET` refuses a TARGET that is no client target, and a
#   host CA; it takes the client target, with the sshd's host key pin.
# - One enrolment: the client says it offers the desktop and the sshd.
# - A person's terminal (`salsa-dev probe term --cmd`) and an agent's shell_run reach the sshd
#   through it, and the desktop still opens on the same link.
# - `salsa target remove` of the client target: the person's open terminal ends, the client exits
#   3, and a shell_run on the ssh target is refused with the reason.
set -euo pipefail
source "$REPO_ROOT/checks/24-vnc-desktop/lib.sh"
CLIENT_BIN=${SALSA_CLIENT_BIN:-$REPO_ROOT/target/release/salsa-client}
CLIENT=""
TERM_PROBE=""
cleanup_shell() {
  [[ -z $CLIENT ]] || kill -TERM "$CLIENT" 2>/dev/null || true
  [[ -z $TERM_PROBE ]] || kill -TERM "$TERM_PROBE" 2>/dev/null || true
  cleanup24
}
trap cleanup_shell EXIT
[[ -x $CLIENT_BIN ]] || fail "$CLIENT_BIN is missing (the build.release check builds it)"

sshd_start
salsa_start
pin=$(grep -o 'self-signed certificate sha256=[0-9a-f]*' "$SALSA_STATE/stderr" | head -n 1 | sed 's/.*=//')
[[ ${#pin} == 64 ]] || fail "no certificate pin in the server's log"
target() { "$SALSA_BIN" target "$@" --state-dir "$SALSA_STATE"; }
target add box --kind vnc --client >/dev/null

# Refused: a computer that is no client target, and a host CA.
rc=0
target add box-sh --client-of nobox --user "$SSHD_USER" --host-key "$SSHD_HOSTKEY" \
  >/dev/null 2>"$W/nobox.err" || rc=$?
((rc != 0)) && grep -q "nobox isn't a Salsa client target" "$W/nobox.err" ||
  fail "--client-of a target that isn't one ($rc): $(head -c 300 "$W/nobox.err")"
ca=$W/ca.pub
ssh-keygen -q -t ed25519 -N '' -f "$W/ca" >/dev/null
rc=0
target add box-sh --client-of box --user "$SSHD_USER" --host-ca "$ca" >/dev/null 2>"$W/ca.err" || rc=$?
((rc != 0)) && grep -q "trusted by its host key's pin" "$W/ca.err" ||
  fail "--client-of with --host-ca ($rc): $(head -c 300 "$W/ca.err")"
target add box-sh --client-of box --user "$SSHD_USER" --host-key "$SSHD_HOSTKEY" >/dev/null
sshd_allow box-sh
target list >"$W/list.txt"
grep -Eq '^box-sh +salsa-client:box ' "$W/list.txt" || fail "target list: $(cat "$W/list.txt")"

# One enrolment, both streams.
code=$(target code box | head -n 1)
"$CLIENT_BIN" enrol "$SALSA_URL" "$code" --pin "$pin" --vnc test-pattern \
  --ssh "127.0.0.1:$SSHD_PORT" --config "$W/client.json" >"$W/client.out" 2>"$W/client.err" &
CLIENT=$!
connected() { grep -q 'connected to' "$W/client.out"; }
wait_for 15 connected || fail "the client didn't connect: $(cat "$W/client.out" "$W/client.err" | tail -c 600)"
grep -q "offering a test pattern, and the sshd at 127.0.0.1:$SSHD_PORT" "$W/client.out" ||
  fail "the client offers: $(grep 'connected to' "$W/client.out")"

# A person's terminal through the client.
"$DEV" probe term --url "$SALSA_SWP" --insecure --target box-sh --cmd 'printf "X-%s\n" DONE' \
  --dump-diffs "$W/term.diffs" >"$W/term.out" 2>"$W/term.err" </dev/null ||
  fail "the terminal on box-sh failed: $(tail -c 600 "$W/term.err")"
grep -q 'X-DONE' "$W/term.diffs" || fail "the terminal on box-sh showed: $(tail -c 300 "$W/term.diffs")"

# An agent's shell_run through it.
mcp() { "$DEV" mcp call --dev --state-dir "$SALSA_STATE" "$@"; }
mcp --open box-sh shell_run '{"cmd": "printf shell-%s ok"}' >"$W/run.json" 2>"$W/run.err" ||
  fail "shell_run on box-sh failed: $(tail -c 400 "$W/run.err")"
jq -e '.isError != true and (tostring | contains("shell-ok"))' "$W/run.json" >/dev/null ||
  fail "shell_run on box-sh answered: $(head -c 400 "$W/run.json")"

# The desktop, on the same link.
desktop P box --hold-ms 100
((RC == 0)) || fail "the desktop probe on box failed ($RC): $(tail -c 600 "$W/P.err")"
jq -e '.error == null and .frames >= 1' "$W/P.json" >/dev/null ||
  fail "the desktop on box: $(jq -c '{error, frames}' "$W/P.json")"
opened=$(grep -c 'a session opened' "$W/client.out" || true)
((opened >= 3)) || fail "the client opened $opened streams, not 3: $(cat "$W/client.out")"

# A person's terminal held open; then the client target is removed.
"$DEV" probe term --url "$SALSA_SWP" --insecure --target box-sh --open-then-close --hold-ms 60000 \
  >"$W/held.out" 2>"$W/held.err" </dev/null &
TERM_PROBE=$!
held() { (($(grep -c 'a session opened' "$W/client.out" || true) >= 4)); }
wait_for 15 held || fail "the held terminal didn't open: $(tail -c 600 "$W/held.err")"
target remove box >"$W/remove.out"
grep -q 'ssh targets reached through it' "$W/remove.out" || fail "target remove said: $(cat "$W/remove.out")"
client_gone() { ! alive "$CLIENT"; }
wait_for 15 client_gone || fail "the client still runs 15 s after its target was removed"
rc=0
wait "$CLIENT" || rc=$?
CLIENT=""
((rc == 3)) || fail "the removed client exited $rc: $(tail -c 300 "$W/client.err")"
term_gone() { ! alive "$TERM_PROBE"; }
wait_for 15 term_gone || fail "the terminal on box-sh still runs 15 s after box was removed"
TERM_PROBE=""
grep -q 'a session ended' "$W/client.out" || fail "the client ended no stream: $(tail -c 300 "$W/client.out")"
rc=0
mcp --open box-sh --open-key after shell_run '{"cmd": "true"}' >"$W/after.json" 2>"$W/after.err" || rc=$?
cat "$W/after.json" "$W/after.err" | grep -q "isn't connected" ||
  fail "a shell_run after box was removed ($rc): $(cat "$W/after.json" "$W/after.err" | head -c 400)"
echo "client-shell: ok"
