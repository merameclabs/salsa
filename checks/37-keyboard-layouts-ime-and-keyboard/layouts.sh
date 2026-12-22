#!/usr/bin/env bash
# Gate 37: the layout fixed at connect, black-box, with the testenvs and `salsa-dev probe desktop
# --keyboard`. FreeRDP's shadow server ignores the client's layout (its X server's, US, makes the
# characters), so what a check sees is the adapter's dev stats and the Unicode events the shadow
# server logs as it ignores them.
# - No layout: the host connects with US (1033, type 4, subtype 0), and keysyms go as scancodes.
# - Each of the eight ids connects with its KLID, keyboard type and subtype.
# - An unknown id is refused with invalid_value.
# - In a German session, printable keysyms go as Unicode events; physical keys still type.
# - A vnc target ignores the layout.
# One probe at a time: they share each testenv's xterm.
set -euo pipefail
source "$REPO_ROOT/checks/37-keyboard-layouts-ime-and-keyboard/lib.sh"
trap cleanup29 EXIT
kb_env

# --- No layout: US, as gates 26 and 29 connect ---------------------------------------------------------
hold_desktop A dev-rdp 8000 --type 'touch kb-us.txt'
wait_for 5 test -f "$R_DIR/kb-us.txt" || fail "keysyms with no layout didn't reach the rdp desktop's shell"
wait_for 3 stats_ok "$A_SID" '.keyboard == {"layout": null, "klid": 1033, "type": 4, "subtype": 0}
  and .keys.unicode == 0' || fail "A: $(jq -c '{keyboard, keys}' "$W/stats-kb.json" 2>/dev/null)"
ended_clean A

# --- Each layout's Windows values -----------------------------------------------------------
for row in us:1033:4:0 gb:2057:4:0 de:1031:4:0 fr:1036:4:0 es:1034:4:0 it:1040:4:0 se:1053:4:0 jp:1041:7:2; do
  IFS=: read -r id klid type sub <<<"$row"
  hold_desktop "L$id" dev-rdp 6000 --keyboard "$id"
  sid_var="L${id}_SID"
  wait_for 3 stats_ok "${!sid_var}" ".keyboard == {\"layout\": \"$id\", \"klid\": $klid, \"type\": $type,
    \"subtype\": $sub}" ||
    fail "--keyboard $id: $(jq -c .keyboard "$W/stats-kb.json" 2>/dev/null), want klid $klid, type $type, subtype $sub"
  ended_clean "L$id"
done

# --- An unknown id is refused at decode -----------------------------------------------------------------
desktop U dev-rdp --keyboard xx --expect-error invalid_value
((RC == 0)) || fail "--keyboard xx wasn't refused with invalid_value: $(cat "$W/U.json") $(tail -c 300 "$W/U.err")"

# --- A German session: printable keysyms go as Unicode events ----------------------------
# `a` and `b` are one UTF-16 unit each: a press and a release apiece in the shadow server's log.
# Return is a named key: a scancode.
before=$(shadow_count "$UNICODE_LINE")
hold_desktop D dev-rdp 8000 --keyboard de --type 'ab'
wait_for 5 stats_ok "$D_SID" '.keys.unicode == 2 and .keys.scancodes == 1 and .keys.dropped == 0' ||
  fail "D's keys: $(jq -c .keys "$W/stats-kb.json" 2>/dev/null), want 2 Unicode events and one scancode"
wait_for 5 shadow_at_least "$UNICODE_LINE" $((before + 4)) ||
  fail "the shadow server logged $(($(shadow_count "$UNICODE_LINE") - before)) Unicode events for D, want 4"
ended_clean D

# --- Physical keys in a German session still type (the shadow server's X layout is US) ----------------
hold_desktop P dev-rdp 8000 --keyboard de --scancodes --type 'echo de-physical > de.txt'
wait_for 5 holds "$R_DIR/de.txt" 'de-physical' ||
  fail "scancodes in a de session didn't reach the shell: $(cat "$R_DIR/de.txt" 2>/dev/null)"
ended_clean P

# --- A vnc target ignores the layout ------------------------------------------------------------------
hold_desktop K dev-vnc 8000 --keyboard de --type 'echo vnc-kb > kb.txt'
wait_for 5 holds "$V_DIR/kb.txt" 'vnc-kb' ||
  fail "a vnc session opened with --keyboard de didn't type: $(cat "$V_DIR/kb.txt" 2>/dev/null)"
ended_clean K
echo ok
