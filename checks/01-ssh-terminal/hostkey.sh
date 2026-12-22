#!/usr/bin/env bash
# Gate 01: with a wrong host-key pin, opening the session fails with host_key_mismatch, and sshd
# never sees an authentication attempt. No credential leaves the gateway before the host is
# verified.
set -euo pipefail
source "$REPO_ROOT/checks/01-ssh-terminal/lib.sh"
trap cleanup EXIT

sshd_start
[[ $SSHD_HOSTKEY == SHA256:* ]] || fail "testenv reported host key '$SSHD_HOSTKEY'; want SHA256:…"
write_config "$GATE_TMP/wrong-pin.toml" "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
salsa_start --config "$GATE_TMP/wrong-pin.toml"

"$DEV" probe term --url "$SALSA_SWP" --insecure --target dev-ssh --expect-error host_key_mismatch ||
  fail "the probe didn't get host_key_mismatch"
sleep 0.5

grep -Eq 'Connection (from|closed by) 127\.0\.0\.1' "$SSHD_LOG" ||
  fail "sshd logged no connection, so the probe never reached the test sshd"
auth='Accepted (publickey|password|keyboard-interactive)|Failed (none|publickey|password|keyboard-interactive)|Postponed |authenticating user|Invalid user'
if grep -Eq "$auth" "$SSHD_LOG"; then
  grep -E "$auth" "$SSHD_LOG" >&2
  fail "sshd saw an authentication attempt despite the host-key mismatch"
fi
echo ok
