#!/usr/bin/env bash
# The Extended Clipboard and a cut text too large to read, black-box: `salsa-dev testenv vnc
# --server tigervnc` behind a vnc target, `salsa-dev probe desktop` as the controller, xclip on
# the testenv's display as the desktop's own programs, and a fake server for what TigerVNC
# doesn't send.
# - To TigerVNC: a Text that Latin-1 can't hold (`héllo ✓ 世界`) is what a program there pastes,
#   byte for byte, from CLIPBOARD and from PRIMARY.
# - From TigerVNC: the same kind of text, set on the X side, arrives as a Text, its two lines
#   separated by one LF.
# - 2 MiB from TigerVNC: 1,048,575 Latin-1 `é` on the X side, which TigerVNC sends as 2,097,150
#   bytes of UTF-8 (the most xclip hands over in one piece: past it, it uses INCR, which Xvnc
#   doesn't follow). The controller gets a `size` notice, the audit log a clipboard.blocked entry,
#   and the session stays open: the text set after it arrives.
# - A policy that keeps the desktop's text there (`to-remote`, `off`): TigerVNC's `notify` of a
#   copy gets no `request`, as the adapter's log says, and the text never reaches Salsa. The
#   controller still gets the `policy` notice, and the audit log a clipboard.blocked entry with no
#   byte count: the edge never had the text to count.
# - A plain ServerCutText of 2 MiB (fake_cut.py; it ended the session with target_protocol
#   before): a `size` notice, and the cut text sent after it arrives.
# - A Rich of text and HTML (the rich clipboard): its text reaches the X CLIPBOARD, and its audit
#   entry names both formats.
# - With RUST_LOG=debug, no text that crossed is in the server's log or the audit log.
set -euo pipefail
source "$REPO_ROOT/checks/29-keyboard-and-clipboard-basics/lib.sh"
C="$REPO_ROOT/checks/desktop"
FAKE=""
cleanup_clipboard() {
  [[ -z $FAKE ]] || kill "$FAKE" 2>/dev/null || true
  cleanup29
}
trap cleanup_clipboard EXIT

N=$RANDOM$RANDOM$RANDOM
IN="héllo ✓ 世界 clipin-$N"
OUT="héllo ✓ 世界 clipout-$N"
AFTER_BIG="after ✓ clipbig-$N"
AFTER_FAKE="after-clipfake-$N"

vnc_start T --server tigervnc
python3 -I "$C/fake_cut.py" "$W/fake.port" $((2 * 1024 * 1024)) "$AFTER_FAKE" 2>"$W/fake.err" &
FAKE=$!
port_written() { [[ -s $W/fake.port ]]; }
wait_for 10 port_written || fail "fake_cut.py wrote no port: $(cat "$W/fake.err")"
{
  clip_toml tiger "$T_PORT" both
  clip_toml fake "$(cat "$W/fake.port")" both
  clip_toml tiger-to "$T_PORT" to-remote
  clip_toml tiger-off "$T_PORT" off
} >"$W/salsa.toml"
RUST_LOG=debug salsa_start --config "$W/salsa.toml"

# The testenv's selection as UTF-8, whatever xclip's locale makes its default target.
x_utf8() { x11 T timeout 5 xclip -o -selection "${1:-clipboard}" -t UTF8_STRING 2>/dev/null || true; }
x_is() { [[ $(x_utf8 "${2:-clipboard}") == "$1" ]]; } # TEXT [SELECTION]
# x_own TARGET <BYTES: xclip owns the testenv's CLIPBOARD, holding stdin's bytes as TARGET.
x_own() {
  cat >"$W/x-own.bytes"
  x11 T xclip -quiet -i -selection clipboard -t "$1" <"$W/x-own.bytes" >/dev/null 2>&1 &
  XCLIPS+=("$!")
}
# The server has read the session's SetEncodings once it has answered the request after it: from
# then on TigerVNC tells the session of a new selection in the Extended Clipboard.
drawn() { dev_stats "$1" "$W/stats.json" && jq -e '.frames >= 1' "$W/stats.json" >/dev/null; }
entries() { # SESSION: its clipboard entries, after the audit queue has written them
  audit_entries "$W/audit.json"
  clip_entries "$W/audit.json" "$1"
}
has_entries() { [[ $(entries "$1") == "$2" ]]; } # SESSION JSON
ended() { probe_done "$1" "${2:-15}" || fail "$1: the probe didn't end: $(tail -c 400 "$W/$1.err")"; }
open_after() { # NAME TEXT: the probe ended on TEXT, with a size notice before it and no error
  jq -e --arg t "$2" '.error == null and .closed == "client_closed"
      and ([.clipboard[].text] == [$t])
      and any(.notices[]; .kind == "clipboard_from_remote" and .action == "blocked" and .detail == "size")' \
    "$W/$1.json" >/dev/null ||
    fail "$1: $(jq -c '{error, closed, notices, clipboard: [.clipboard[] | {bytes}]}' "$W/$1.json")"
}

# --- to TigerVNC ----------------------------------------------------------------------------------
# The text is the session's until a program pastes: the session stays open while xclip asks.
hold_desktop P1 tiger 60000 --clipboard-send "$IN"
wait_for 15 x_is "$IN" || fail "the Text didn't reach the X CLIPBOARD in UTF-8: '$(x_utf8 | head -c 200)'"
x_is "$IN" primary || fail "the Text didn't reach PRIMARY: '$(x_utf8 primary | head -c 200)'"
IN_BYTES=$(printf '%s' "$IN" | wc -c)
wait_for 5 has_entries "$P1_SID" "[[\"clipboard.transferred\",\"to_remote\",$IN_BYTES,null]]" ||
  fail "P1's audit entries: $(entries "$P1_SID")"
kill -TERM "$P1_PROBE" 2>/dev/null || true
ended P1

# --- a rich paste to TigerVNC --------------------------------------------------------------------
# A Rich of text and HTML: the edge takes both (the target's default formats), the audit names
# them, and VNC's Extended Clipboard carries the text.
RICH="rich ✓ cliprich-$N"
hold_desktop P1R tiger 60000 --clipboard-send "$RICH" --clipboard-send-html "<b>$RICH</b>"
wait_for 15 x_is "$RICH" || fail "the Rich's text didn't reach the X CLIPBOARD: '$(x_utf8 | head -c 200)'"
rich_audited() {
  audit_entries "$W/audit.json"
  jq -e --arg s "$P1R_SID" '[.entries[] | select(.subject == $s and .action == "clipboard.transferred")
    | [.detail.direction, .detail.formats]] == [["to_remote", "text,html"]]' "$W/audit.json" >/dev/null
}
wait_for 5 rich_audited || fail "P1R's audit entries: $(entries "$P1R_SID")"
kill -TERM "$P1R_PROBE" 2>/dev/null || true
ended P1R

# --- from TigerVNC ---------------------------------------------------------------------------------
hold_desktop P2 tiger 30000 --until-clipboard 1
wait_for 15 drawn "$P2_SID" || fail "P2 drew no frame"
printf '%s\nline 2\n' "$OUT" | x_own UTF8_STRING
ended P2 35
jq -e --arg t "$OUT"$'\nline 2\n' '.error == null and .closed == "client_closed"
    and ([.clipboard[] | [.text, .bytes]] == [[$t, ($t | utf8bytelength)]]) and .notices == []' \
  "$W/P2.json" >/dev/null ||
  fail "the desktop's text didn't arrive in UTF-8: $(jq -c '{error, closed, notices, clipboard}' "$W/P2.json")"
OUT_BYTES=$(printf '%s\nline 2\n' "$OUT" | wc -c)
wait_for 5 has_entries "$P2_SID" "[[\"clipboard.transferred\",\"from_remote\",$OUT_BYTES,null]]" ||
  fail "P2's audit entries: $(entries "$P2_SID")"

# --- 2 MiB from TigerVNC ----------------------------------------------------------------------------
hold_desktop P3 tiger 60000 --until-clipboard 1
wait_for 15 drawn "$P3_SID" || fail "P3 drew no frame"
head -c 1048575 /dev/zero | tr '\0' '\351' | x_own STRING
# The next text waits for this one's refusal: a new owner would answer TigerVNC in its place.
wait_for 30 has_entries "$P3_SID" '[["clipboard.blocked","from_remote",null,"size"]]' ||
  fail "P3: no clipboard.blocked entry with size for the 2 MiB text: $(entries "$P3_SID")"
printf '%s' "$AFTER_BIG" | x_own UTF8_STRING
ended P3 35
open_after P3 "$AFTER_BIG"

# --- a policy that keeps the desktop's text there -------------------------------------------------
# The probe holds the session until the refusal is audited, then reports the notice it got.
KEPT="kept ✓ clipkept-$N"
for t in tiger-to tiger-off; do
  K=K${t#tiger-}
  hold_desktop "$K" "$t" 30000 --end-file "$W/$K.end"
  sid_var=${K}_SID
  wait_for 15 drawn "${!sid_var}" || fail "$K drew no frame"
  printf '%s' "$KEPT" | x_own UTF8_STRING
  wait_for 15 has_entries "${!sid_var}" '[["clipboard.blocked","from_remote",null,"policy"]]' ||
    fail "$t: no clipboard.blocked entry with policy and no byte count: $(entries "${!sid_var}")"
  touch "$W/$K.end"
  ended "$K"
  jq -e '.error == null and .clipboard == []
      and any(.notices[]; .kind == "clipboard_from_remote" and .action == "blocked" and .detail == "policy")' \
    "$W/$K.json" >/dev/null ||
    fail "$t: $(jq -c '{error, closed, notices, clipboard: [.clipboard[] | {bytes}]}' "$W/$K.json")"
done
log_has "not asking for the server's text: the policy keeps it there" ||
  fail "the adapter's log doesn't say it asked TigerVNC for no text"

# --- a plain ServerCutText of 2 MiB -----------------------------------------------------------------
# In the foreground: the fake sends everything at once, and the session is over before
# hold_desktop could find its adapter.
desktop P4 fake --hold-ms 30000 --until-clipboard 1
[[ $RC == 0 ]] || fail "P4: the probe exited $RC: $(tail -c 600 "$W/P4.err")"
open_after P4 "$AFTER_FAKE"
P4_SID=$(jq -r .session_id "$W/P4.json")
wait_for 5 has_entries "$P4_SID" \
  "[[\"clipboard.blocked\",\"from_remote\",null,\"size\"],[\"clipboard.transferred\",\"from_remote\",${#AFTER_FAKE},null]]" ||
  fail "P4's audit entries: $(entries "$P4_SID")"
if log_has 'rfb protocol violation'; then fail "the server's log has an rfb protocol violation"; fi

# --- Secrecy ------------------------------------------------------------------------------------------
audit_entries "$W/audit.json"
# Each text's own token, what they share, and a run of each 2 MiB text.
for t in "clipin-$N" "clipout-$N" "clipbig-$N" "clipkept-$N" "clipfake-$N" "世界" "éééééééééééééééé" "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"; do
  if grep -qF -- "$t" "$SALSA_STATE/stderr"; then
    fail "the server's log holds a clipboard text: $(grep -F -- "$t" "$SALSA_STATE/stderr" | head -n 1 | cut -c 1-300)"
  fi
  if grep -qF -- "$t" "$W/audit.json"; then fail "the audit log holds a clipboard text"; fi
done
grep -q 'DEBUG' "$SALSA_STATE/stderr" || fail "the server's log has no DEBUG line: RUST_LOG=debug didn't take"
echo "the Extended Clipboard: UTF-8 both ways with TigerVNC, 2 MiB from it and in a plain ServerCutText are size notices that leave the session open, and a policy that keeps its text there asks for none"
