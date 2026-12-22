#!/usr/bin/env bash
# Gate 14: keys stay where they belong. At RUST_LOG=debug, across a terminal session and an agent
# session that renew their certificates, no line of the CA's private key and no `PRIVATE KEY` is in
# salsa serve's log (every process's), and the CA key's body is in no other file of the state
# directory.
set -euo pipefail
source "$REPO_ROOT/checks/14-ssh-certificates-and-host-trust/lib.sh"
trap cleanup14 EXIT

sshd_up a
allow a dev-ssh
{
  printf '[ssh]\ncert_ttl_s = 6\n\n'
  ttable dev-ssh a pin
} >"$W/dev.toml"
RUST_LOG=debug devserve "$W/dev" "$W/dev.toml"
trust a "$W/dev"
"$DEV" probe term --url "$SWP" --insecure --target dev-ssh --open-then-close --hold-ms 5000 >"$W/term.out" 2>&1 ||
  fail "the terminal session failed: $(tail -c 300 "$W/term.out")"
acli exec1 "$AF" exec dev-ssh -- 'sleep 5; echo hygiene-ok'
want_rc exec1 0
renewed() { [[ $(loglines 'ssh certificate issued' | jq -s '[.[] | select(.renewal)] | length') -ge 2 ]]; }
until_ok 10 renewed || fail "no renewals were logged: $(grep 'ssh certificate' "$LOG_FILE" | tail -n 3)"
grep -q 'DEBUG' "$LOG_FILE" || fail "the log has no DEBUG lines: RUST_LOG=debug didn't take"
salsa_stop || fail "salsa serve didn't stop cleanly"

KEY=$W/dev/keys/ssh-user-ca
sed -e '/-----/d' -e '/^$/d' "$KEY" >"$W/key-lines"
[[ -s $W/key-lines ]] || fail "the CA key has no body"
if grep -nF -f "$W/key-lines" "$LOG_FILE"; then fail "a line of the CA's private key is in the log"; fi
if grep -nF 'PRIVATE KEY' "$LOG_FILE"; then fail "the log holds a private key"; fi
others=$(grep -rlF -f "$W/key-lines" "$W/dev" | grep -vxF "$KEY" || true)
[[ -z $others ]] || fail "the CA key's body is in other files of the state directory: $others"
echo ok
