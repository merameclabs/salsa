#!/usr/bin/env bash
# Gate 29: typing through the gateway, black-box, with the testenvs and `salsa-dev probe desktop`.
# The proof of a typed command is a file its shell wrote in the testenv's directory.
# - VNC: accented letters and an emoji, as Unicode keysyms, reach the xterm's shell.
# - RDP, keysyms (translated mode): unshifted characters go as scancodes, with no Unicode event.
# - RDP, keysyms with Shift held (--with-shift): mixed case and shifted punctuation arrive.
# - RDP: characters the US layout lacks go as Unicode events, one per UTF-16 unit; FreeRDP's
#   shadow server ignores them, and the session stays open.
# - RDP, --scancodes (physical mode): as in gate 26's checks.
# One probe at a time: they share each testenv's xterm.
set -euo pipefail
source "$REPO_ROOT/checks/29-keyboard-and-clipboard-basics/lib.sh"
trap cleanup29 EXIT

vnc_start V
rdp_start R
{
  vnc_toml dev-vnc "$V_PORT"
  rdp_toml dev-rdp "$R_PORT" "$R_CERT" dev-rdp-pw "$R_USER"
} >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"
secret dev-rdp-pw dev-rdp "$R_PASSWORD"

holds() { [[ -f $1 ]] && grep -qxF -- "$2" "$1"; } # FILE LINE
keys() { # SESSION JQ: the dev stats' keys satisfy JQ
  dev_stats "$1" "$W/stats-keys.json" && jq -e ".keys | $2" "$W/stats-keys.json" >/dev/null
}
ended_clean() { # NAME
  probe_done "$1" 15 || fail "$1: the probe didn't end"
  jq -e '.error == null and .closed == "client_closed"' "$W/$1.json" >/dev/null ||
    fail "$1: $(cat "$W/$1.json") $(tail -c 400 "$W/$1.err")"
}

# --- VNC: Unicode keysyms -----------------------------------------------------------------------------
hold_desktop U dev-vnc 8000 --type 'echo é😀ß > u.txt'
wait_for 5 holds "$V_DIR/u.txt" 'é😀ß' ||
  fail "Unicode keysyms didn't reach the vnc desktop's shell: $(od -c "$V_DIR/u.txt" 2>/dev/null | head -n 3)"
ended_clean U

# --- RDP: keysyms that the US layout has, unshifted -----------------------------------------------------
# 'touch abc-123.txt' and Return: 18 presses, none of which needs Shift.
hold_desktop T dev-rdp 8000 --type 'touch abc-123.txt'
wait_for 5 test -f "$R_DIR/abc-123.txt" || fail "keysyms didn't reach the rdp desktop's shell as scancodes"
wait_for 3 keys "$T_SID" '.scancodes >= 18 and .unicode == 0 and .dropped == 0' ||
  fail "T's keys: $(jq -c .keys "$W/stats-keys.json" 2>/dev/null)"
ended_clean T

# --- RDP: keysyms with Shift held, as a person types ----------------------------------------------------
hold_desktop S dev-rdp 8000 --type 'echo Typed_OK:42 > s.txt' --with-shift
wait_for 5 holds "$R_DIR/s.txt" 'Typed_OK:42' ||
  fail "shifted keysyms didn't reach the rdp desktop's shell: $(cat "$R_DIR/s.txt" 2>/dev/null)"
wait_for 3 keys "$S_SID" '.unicode == 0' || fail "S sent Unicode events: $(jq -c .keys "$W/stats-keys.json" 2>/dev/null)"
ended_clean S

# --- RDP: what the layout lacks goes as Unicode events --------------------------------------------------
# é is one UTF-16 unit and 😀 two; Return is a scancode.
hold_desktop X dev-rdp 8000 --type 'é😀'
wait_for 5 keys "$X_SID" '.unicode == 3 and .scancodes == 1 and .dropped == 0' ||
  fail "X's keys: $(jq -c .keys "$W/stats-keys.json" 2>/dev/null)"
ended_clean X

# --- RDP: a capital with no Shift held is a Unicode event, not a scancode --------------------------------
hold_desktop C dev-rdp 8000 --type 'A'
wait_for 5 keys "$C_SID" '.unicode == 1 and .scancodes == 1' ||
  fail "C's keys: $(jq -c .keys "$W/stats-keys.json" 2>/dev/null)"
ended_clean C

# --- RDP: physical mode still types ----------------------------------------------------------------------
hold_desktop P dev-rdp 8000 --type 'echo typed-physical > p.txt' --scancodes
wait_for 5 holds "$R_DIR/p.txt" 'typed-physical' ||
  fail "scancodes didn't reach the rdp desktop's shell: $(cat "$R_DIR/p.txt" 2>/dev/null)"
ended_clean P
echo ok
