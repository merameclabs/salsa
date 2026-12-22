#!/usr/bin/env bash
# Gate 29: the clipboard through the gateway, black-box: one vnc testenv behind five targets with
# different policies, `salsa-dev probe desktop` as the controller, and xclip on the testenv's
# display as the desktop's own programs.
# - both: a Text reaches the X CLIPBOARD and PRIMARY; text set on the X side arrives as a Text,
#   decoded from Latin-1. Each is one clipboard.transferred entry with its direction and bytes.
# - to-remote, from-remote and off: each blocks what it should, with the notice and a
#   clipboard.blocked entry, and passes the rest.
# - clipboard_max_bytes: one byte over is blocked with `size`; the limit itself passes.
# - An rdp target on the shadow server, which has no CLIPRDR: `unsupported`.
# - With RUST_LOG=debug, no text that crossed or was blocked is in the server's log, or in the
#   audit log. (At trace, other crates print the bytes of whole frames, keystrokes included; the
#   edge's own trace lines are the Rust test clipboard_transfers_are_audited_without_their_text's.)
# x11vnc holds back the desktop's text for 15 s after a viewer connects, once: the first
# from-the-target wait is long, and the later ones short.
set -euo pipefail
source "$REPO_ROOT/checks/29-keyboard-and-clipboard-basics/lib.sh"
trap cleanup29 EXIT

vnc_start A
rdp_start R
{
  clip_toml both "$A_PORT" both
  clip_toml to-only "$A_PORT" to-remote
  clip_toml from-only "$A_PORT" from-remote
  clip_toml none "$A_PORT" off
  clip_toml small "$A_PORT" both 16
  rdp_toml dev-rdp "$R_PORT" "$R_CERT" dev-rdp-pw "$R_USER"
} >"$W/salsa.toml"
RUST_LOG=debug salsa_start --config "$W/salsa.toml"
secret dev-rdp-pw dev-rdp "$R_PASSWORD"

N=$RANDOM$RANDOM
TOKENS=()
token() { # VAR LABEL: a fresh text of letters, digits and dashes, remembered for the secrecy check
  printf -v "$1" '%s-%s-%s' "$2" "$N" "$RANDOM"
  TOKENS+=("${!1}")
}
notice() { # NAME KIND DETAIL: the probe's JSON has that blocked notice
  jq -e --arg k "$2" --arg d "$3" 'any(.notices[]; .kind == $k and .action == "blocked" and .detail == $d)' \
    "$W/$1.json" >/dev/null
}
ended() { probe_done "$1" "${2:-15}" || fail "$1: the probe didn't end: $(tail -c 400 "$W/$1.err")"; }
entries() { # SESSION: its clipboard entries, after the audit queue has written them
  audit_entries "$W/audit.json"
  clip_entries "$W/audit.json" "$1"
}
has_entries() { [[ $(entries "$1") == "$2" ]]; } # SESSION JSON

# --- both: to the target ---------------------------------------------------------------------------------
token T1 to-remote
hold_desktop P1 both 4000 --clipboard-send "$T1"
wait_for 5 x_holds A "$T1" || fail "the Text didn't reach the X CLIPBOARD: '$(x_get A)'"
x_holds A "$T1" primary || fail "the Text didn't reach PRIMARY: '$(x_get A primary)'"
ended P1
wait_for 5 has_entries "$P1_SID" "[[\"clipboard.transferred\",\"to_remote\",${#T1},null]]" ||
  fail "P1's audit entries: $(entries "$P1_SID")"

# --- both: from the target, Latin-1 ------------------------------------------------------------------------
token T2 from-remote
hold_desktop P2 both 30000 --until-clipboard 1
x_set A "caf\\351-$T2"
ended P2 35
jq -e --arg t "café-$T2" '.error == null and any(.clipboard[]; .text == $t and .bytes == ($t | utf8bytelength))' \
  "$W/P2.json" >/dev/null || fail "the desktop's text didn't arrive, decoded from Latin-1: $(jq -c .clipboard "$W/P2.json")"
BYTES2=$((${#T2} + 6)) # "café-" is 6 bytes of UTF-8
wait_for 5 has_entries "$P2_SID" "[[\"clipboard.transferred\",\"from_remote\",$BYTES2,null]]" ||
  fail "P2's audit entries: $(entries "$P2_SID")"

# --- to-remote only ---------------------------------------------------------------------------------------
token T3 to-only-in
token T4 to-only-out
hold_desktop P3 to-only 8000 --clipboard-send "$T3"
wait_for 5 x_holds A "$T3" || fail "to-only: the Text didn't reach the X CLIPBOARD"
x_set A "$T4"
blocked3() { entries "$P3_SID" | jq -e 'any(.[]; .[0] == "clipboard.blocked" and .[1] == "from_remote" and .[3] == "policy")' >/dev/null; }
wait_for 8 blocked3 || fail "to-only: no clipboard.blocked entry for the desktop's text: $(entries "$P3_SID")"
ended P3
notice P3 clipboard_from_remote policy || fail "to-only: no clipboard_from_remote notice: $(jq -c .notices "$W/P3.json")"
jq -e '.clipboard == []' "$W/P3.json" >/dev/null || fail "to-only: a Text arrived: $(jq -c .clipboard "$W/P3.json")"

# --- from-remote only -------------------------------------------------------------------------------------
token T5 from-only-in
token T6 from-only-out
hold_desktop P4 from-only 15000 --clipboard-send "$T5" --until-clipboard 1
x_set A "$T6"
ended P4 20
notice P4 clipboard_to_remote policy || fail "from-only: no clipboard_to_remote notice: $(jq -c .notices "$W/P4.json")"
jq -e --arg t "$T6" 'any(.clipboard[]; .text == $t)' "$W/P4.json" >/dev/null ||
  fail "from-only: the desktop's text didn't arrive: $(jq -c .clipboard "$W/P4.json")"
if x_holds A "$T5" || x_holds A "$T5" primary; then fail "from-only: the blocked Text reached the X server"; fi
wait_for 5 has_entries "$P4_SID" "[[\"clipboard.blocked\",\"to_remote\",${#T5},\"policy\"],[\"clipboard.transferred\",\"from_remote\",${#T6},null]]" ||
  fail "P4's audit entries: $(entries "$P4_SID")"

# --- off --------------------------------------------------------------------------------------------------
token T7 off-in
token T8 off-out
hold_desktop P5 none 8000 --clipboard-send "$T7"
x_set A "$T8"
blocked5() { entries "$P5_SID" | jq -e 'any(.[]; .[1] == "from_remote" and .[3] == "policy") and any(.[]; .[1] == "to_remote" and .[3] == "policy")
    and all(.[]; .[0] == "clipboard.blocked")' >/dev/null; }
wait_for 8 blocked5 || fail "off: the audit entries: $(entries "$P5_SID")"
ended P5
notice P5 clipboard_to_remote policy || fail "off: no clipboard_to_remote notice: $(jq -c .notices "$W/P5.json")"
notice P5 clipboard_from_remote policy || fail "off: no clipboard_from_remote notice: $(jq -c .notices "$W/P5.json")"
jq -e '.clipboard == []' "$W/P5.json" >/dev/null || fail "off: a Text arrived: $(jq -c .clipboard "$W/P5.json")"
if x_holds A "$T7"; then fail "off: the blocked Text reached the X server"; fi

# --- clipboard_max_bytes = 16 -------------------------------------------------------------------------------
OVER="over-$N-0123456789"
OVER=${OVER:0:17}
FITS=${OVER:0:16}
TOKENS+=("$FITS") # OVER's first 16 bytes: finding it finds either
hold_desktop P6 small 4000 --clipboard-send "$OVER"
ended P6
notice P6 clipboard_to_remote size || fail "small: 17 bytes weren't blocked with size: $(jq -c .notices "$W/P6.json")"
if x_holds A "$OVER"; then fail "small: 17 bytes reached the X server"; fi
wait_for 5 has_entries "$P6_SID" '[["clipboard.blocked","to_remote",17,"size"]]' || fail "P6's audit entries: $(entries "$P6_SID")"
hold_desktop P7 small 4000 --clipboard-send "$FITS"
wait_for 5 x_holds A "$FITS" || fail "small: 16 bytes didn't reach the X CLIPBOARD: '$(x_get A)'"
ended P7

# --- an rdp target whose server has no clipboard channel -------------------------------------------------------
token T9 rdp-in
hold_desktop P8 dev-rdp 6000 --clipboard-send "$T9"
ended P8
notice P8 clipboard_to_remote unsupported || fail "dev-rdp: no unsupported notice: $(jq -c .notices "$W/P8.json")"
jq -e '.error == null and .closed == "client_closed"' "$W/P8.json" >/dev/null || fail "dev-rdp: $(cat "$W/P8.json")"

# --- Secrecy ------------------------------------------------------------------------------------------------
audit_entries "$W/audit.json"
[[ $(jq '[.entries[] | select(.action | startswith("clipboard."))] | length' "$W/audit.json") -ge 9 ]] ||
  fail "the audit log has fewer clipboard entries than this check made: $(jq -c '[.entries[] | .action]' "$W/audit.json")"
for t in "${TOKENS[@]}"; do
  if grep -qF -- "$t" "$SALSA_STATE/stderr"; then
    fail "the server's log holds a clipboard text: $(grep -F -- "$t" "$SALSA_STATE/stderr" | head -n 1 | cut -c 1-300)"
  fi
  if grep -qF -- "$t" "$W/audit.json"; then fail "the audit log holds a clipboard text"; fi
done
grep -q 'DEBUG' "$SALSA_STATE/stderr" || fail "the server's log has no DEBUG line: RUST_LOG=debug didn't take"
echo ok
