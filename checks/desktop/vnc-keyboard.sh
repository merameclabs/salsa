#!/usr/bin/env bash
# The VNC keyboard extensions, black-box: `salsa-dev testenv vnc --server tigervnc --raw-keyboard`
# behind a vnc target, `salsa-dev probe desktop` as a person's page, xdotool on the testenv's
# display, and x11vnc, which has neither extension, beside it.
# - QEMU's Extended Key Event: TigerVNC confirms it, and a key typed with its scancode reaches X as
#   that key's keycode. `touch kb-a` sent as its keysyms with the scancodes of `touch kb-q` (the keys
#   a page on an AZERTY layout sends) makes kb-q, typed by the scancodes in the server's US layout
#   (-RawKeyboard types them as QEMU does). x11vnc gets the same keys as keysyms: kb-a.
# - LED state: Caps Lock turned on on the X server (xdotool) before the session reaches it as
#   TigerVNC's LED state, and the page's lock states (`Sync` 0) turn it off before the first key:
#   the file is kb-q, not the `TOUCH KB-Q` Caps Lock would type, and the dev stats say one toggle,
#   with the server's Caps Lock off. On x11vnc, which reports no LED state, nothing is toggled.
set -euo pipefail
source "$REPO_ROOT/checks/26-rdp-desktop/lib.sh"
trap cleanup26 EXIT

vnc_start T --server tigervnc --raw-keyboard
vnc_start X
jq -e '.server == "tigervnc" and .raw_keyboard == true' "$T_OUT" >/dev/null || fail "testenv T's JSON: $(cat "$T_OUT")"
{
  vnc_toml tiger "$T_PORT"
  vnc_toml x11vnc "$X_PORT"
} >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"

keyboard_is() { # SESSION JQ: the session's dev stats' keyboard matches
  dev_stats "$1" "$W/stats-kb.json" && jq -e ".keyboard | $2" "$W/stats-kb.json" >/dev/null
}
ended() { # NAME: the hold ends at its end file
  : >"$W/$1.end"
  probe_done "$1" 15 || fail "$1: the probe didn't end: $(tail -c 400 "$W/$1.err")"
  jq -e '.error == null' "$W/$1.json" >/dev/null || fail "$1: $(jq -c '{error, closed}' "$W/$1.json")"
}
KEYS=(--sync 0 --type 'touch kb-a' --codes-of 'touch kb-q')

# --- TigerVNC: Caps Lock on before the session, keys by their scancodes -------------------------------
x11 T xdotool key Caps_Lock
hold_desktop P tiger 15000 --end-file "$W/P.end" "${KEYS[@]}"
wait_for 5 test -f "$T_DIR/kb-q" ||
  fail "the scancodes of 'touch kb-q' made no kb-q on TigerVNC: $(command ls "$T_DIR"); keyboard $(jq -c .keyboard "$W/stats-kb.json" 2>/dev/null)"
[[ ! -e $T_DIR/kb-a ]] || fail "TigerVNC typed the keysyms (kb-a), not the scancodes"
# 10 characters and Return, each pressed and released, after one toggle of Caps Lock; the server
# reports it off.
wait_for 3 keyboard_is "$P_SID" '.qemu_keys == true and .qemu_key_events == 22 and .lock_toggles == 1
  and .leds == 0' || fail "P's keyboard: $(jq -c .keyboard "$W/stats-kb.json" 2>/dev/null)"
ended P

# --- x11vnc: keysyms, and no LED state -------------------------------------------------------------------
hold_desktop Q x11vnc 15000 --end-file "$W/Q.end" "${KEYS[@]}"
wait_for 5 test -f "$X_DIR/kb-a" || fail "x11vnc didn't type the keysyms: $(command ls "$X_DIR")"
[[ ! -e $X_DIR/kb-q ]] || fail "x11vnc typed the scancodes"
wait_for 3 keyboard_is "$Q_SID" '.qemu_keys == false and .qemu_key_events == 0 and .lock_toggles == 0
  and .leds == null' || fail "Q's keyboard: $(jq -c .keyboard "$W/stats-kb.json" 2>/dev/null)"
ended Q
if log_has 'rfb protocol violation'; then fail "the server's log has an rfb protocol violation"; fi
echo "the VNC keyboard extensions: TigerVNC types keys by their scancodes and its Caps Lock follows the page's; x11vnc types keysyms"
