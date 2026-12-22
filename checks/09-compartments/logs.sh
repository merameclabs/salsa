#!/usr/bin/env bash
# Gate 09: hygiene. At RUST_LOG=debug, across a terminal session and an agent session whose
# target has a secret bound to it (in the vault), every process logs (the supervisor, the edge,
# the dialer and the adapters), and no line holds an access token (the tokens its requests
# carried, from gate 05's auth_headers), the secret's value or a line of the private key (the
# user CA's, the only one there is).
set -euo pipefail
source "$REPO_ROOT/checks/09-compartments/lib.sh"
trap jobs_cleanup EXIT

sshd_start
# shellcheck disable=SC2034  # gate 05's jobs_cleanup (target_kill) reads it
TARGET_HOME=$SSHD_DIR/home
SECRET="phase09-gate-secret-$RANDOM$RANDOM"
target_toml dev-ssh "$SSHD_PORT" "$SSHD_HOSTKEY" >"$W/salsa.toml"
RUST_LOG=debug salsa_start --config "$W/salsa.toml"
# The secret is in the vault, set on stdin through printf before any session opens.
printf '%s\n' "$SECRET" | "$SALSA_BIN" secret set gate-secret --target dev-ssh --state-dir "$SALSA_STATE" \
  >/dev/null 2>"$W/secret.err" || fail "salsa secret set failed: $(cat "$W/secret.err")"
serve_env

hold_terminal T 3000
api POST /sessions '{"target":"dev-ssh"}'
expect 201
H=$(jq -r .handle "$RESP")
api POST "/sessions/$H/jobs" '{"cmd":"echo logged-ok"}'
expect 201
dead() { ! alive "$1"; }
wait_for 15 dead "$T_PROBE" || fail "the terminal session didn't end"
api DELETE "/sessions/$H"
expect 204
salsa_stop || fail "salsa serve didn't stop cleanly"

LOG=$SALSA_STATE/stderr
grep -q 'DEBUG' "$LOG" || fail "the log has no DEBUG lines, so RUST_LOG=debug didn't apply"
log_has 'adapter started' || fail "no 'adapter started' line from the supervisor"
log_has '\bdialed\b' || fail "no 'dialed' line from the dialer"
log_has 'sandbox applied' || fail "no 'sandbox applied' line from an adapter"
log_has 'job started' || fail "no 'job started' line from the edge"

leaks=0
check_absent() { # WHAT NEEDLE
  if grep -qF -- "$2" "$LOG" "$SALSA_STATE/stdout"; then
    echo "FAIL: the log holds $1" >&2
    leaks=1
  fi
}
[[ -s $W/tokens ]] || fail "no access tokens were collected to look for"
while IFS= read -r token; do
  check_absent "an access token" "$token"
done <"$W/tokens"
check_absent "the vault secret's value" "$SECRET"
# The only SSH private key on disk is the user CA's: sessions' keys never leave their adapters.
while IFS= read -r line; do
  [[ $line == -----* || ${#line} -lt 16 ]] && continue
  check_absent "a line of the user CA's private key" "$line"
done <"$SALSA_STATE/keys/ssh-user-ca"
((leaks == 0)) || exit 1
echo ok
