#!/usr/bin/env bash
# Gate 26: opens that must fail, and how, black-box.
# - A pin that isn't the server's certificate: certificate_mismatch, with the presented
#   certificate's SHA-256 in the adapter's log line, and no `rdp connected`.
# - A wrong password: auth_failed. A password_ref with no secret in the vault: auth_failed, before
#   any adapter starts.
# - A closed port: target_unreachable.
# - Each failed open leaves no process of its session behind, and the right target still opens.
set -euo pipefail
source "$REPO_ROOT/checks/26-rdp-desktop/lib.sh"
trap cleanup26 EXIT

rdp_start A
WRONG_CERT=$(printf '%s' "$A_CERT" | tr '0-9a-f' '1-9a-f0')
{
  rdp_toml dev-rdp "$A_PORT" "$A_CERT" dev-rdp-pw "$A_USER"
  rdp_toml bad-pin "$A_PORT" "$WRONG_CERT" dev-rdp-pw "$A_USER"
  rdp_toml bad-password "$A_PORT" "$A_CERT" bad-password-pw "$A_USER"
  rdp_toml no-secret "$A_PORT" "$A_CERT" no-such-secret "$A_USER"
  rdp_toml closed-port "$(free_port)" "$A_CERT" dev-rdp-pw "$A_USER"
} >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"
secret_for dev-rdp-pw "$A_PASSWORD" dev-rdp bad-pin closed-port
secret_for bad-password-pw "not-${A_PASSWORD}" bad-password

refused() { # NAME TARGET CODE
  desktop "$1" "$2" --expect-error "$3"
  [[ $RC == 0 ]] || fail "$2: the open didn't fail with $3: $(cat "$W/$1.json") $(tail -c 400 "$W/$1.err")"
}
no_session_left() { [[ -z $(tree_role adapter) && -z $(tree_role frame) && -z $(tree_role encode) ]]; }

refused pin bad-pin certificate_mismatch
log_has "presented=\"?$A_CERT" || fail "no log line names the certificate the server presented ($A_CERT)"
log_has 'rdp connected' "port=\"?$A_PORT" && fail "a session logged 'rdp connected' with a certificate that isn't its pin"
wait_for 5 no_session_left || fail "the refused session's processes are still running"

refused password bad-password auth_failed
wait_for 5 no_session_left || fail "the session refused by the server is still running"
refused secret no-secret auth_failed
refused closed closed-port target_unreachable
wait_for 5 no_session_left || fail "the unreachable session's processes are still running"

desktop good dev-rdp
[[ $RC == 0 ]] || fail "dev-rdp didn't open after the refusals: $(tail -c 600 "$W/good.err")"
jq -e '.error == null and .frames >= 1 and .closed == "client_closed"' "$W/good.json" >/dev/null ||
  fail "dev-rdp after the refusals: $(cat "$W/good.json")"
echo ok
