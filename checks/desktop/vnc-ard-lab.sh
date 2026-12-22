#!/usr/bin/env bash
# Apple Remote Desktop authentication against a real Mac (in a lab): macOS Screen Sharing, which
# greets with RFB 3.889 and offers security type 30 (ARD) beside Apple's own.
#
#   REPO_ROOT=$PWD bash checks/desktop/vnc-ard-lab.sh HOST USER PASSWORD_FILE
#
# HOST's port 5900 is Screen Sharing; USER is a macOS account (its short or full name) and
# PASSWORD_FILE holds its password on one line. With the release salsa and salsa-dev, it checks:
# - a vnc target with the user and the password opens the Mac's desktop through salsa serve, and
#   the adapter's `vnc connected` says security=ard and rfb=3.8; the desktop draws;
# - a wrong password, and the password without a user, are auth_failed.
# A Mac in AWS is a mac2.metal dedicated host.
set -euo pipefail
: "${REPO_ROOT:?set REPO_ROOT to the repository}"
export SALSA_BIN=${SALSA_BIN:-$REPO_ROOT/target/release/salsa}
export SALSA_DEV_BIN=${SALSA_DEV_BIN:-$REPO_ROOT/target/release/salsa-dev}
source "$REPO_ROOT/checks/26-rdp-desktop/lib.sh"
trap cleanup26 EXIT

[[ $# == 3 ]] || fail "usage: vnc-ard-lab.sh HOST USER PASSWORD_FILE"
HOST=$1 MAC_USER=$2
PW=$(head -n 1 "$3")
[[ -n $PW ]] || fail "$3 has no password"

mac_toml() { # NAME [USER] PASSWORD_REF
  printf '[[target]]\nname = "%s"\nkind = "vnc"\nhost = "%s"\nport = 5900\n' "$1" "$HOST"
  if [[ -n $2 ]]; then printf 'user = "%s"\n' "$2"; fi
  printf 'password_ref = "%s"\n\n' "$3"
}
{
  mac_toml mac "$MAC_USER" mac-password
  mac_toml mac-wrong "$MAC_USER" mac-wrong
  mac_toml mac-no-user "" mac-no-user
} >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"
secret mac-password mac "$PW"
secret mac-wrong mac-wrong "not-$PW"
secret mac-no-user mac-no-user "$PW"

# Opened, drawn, closed by the probe; and the adapter's line.
desktop mac mac --hold-ms 3000
[[ $RC == 0 ]] || fail "mac: the probe exited $RC: $(tail -c 600 "$W/mac.err")"
jq -e '.error == null and .frames >= 1 and (.surface | .[0] > 0 and .[1] > 0) and .closed == "client_closed"' \
  "$W/mac.json" >/dev/null || fail "mac: $(cat "$W/mac.json")"
sid=$(jq -r .session_id "$W/mac.json")
log_has 'vnc connected' "$(regex_quote "$sid")" 'security="?ard"?( |$)' 'rfb="?3\.8"?( |$)' ||
  fail "mac: no 'vnc connected' line with $sid, security=ard and rfb=3.8"
echo "mac: opened over ARD: $(jq -c '{surface, first_frame_ms, frames}' "$W/mac.json")"

for name in mac-wrong mac-no-user; do
  desktop "$name" "$name" --expect-error auth_failed
  [[ $RC == 0 ]] || fail "$name: the probe exited $RC: $(tail -c 600 "$W/$name.err")"
  jq -e '.error == "auth_failed" and .session_id == null' "$W/$name.json" >/dev/null ||
    fail "$name: $(cat "$W/$name.json"), want error auth_failed"
  echo "$name: refused, auth_failed"
done
if grep -qF -- "$PW" "$SALSA_STATE/stderr" "$SALSA_STATE/stdout"; then
  fail "the password is in salsa serve's output"
fi
echo "vnc-ard-lab: ok"
