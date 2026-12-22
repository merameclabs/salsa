#!/usr/bin/env bash
# Gate 24: opening desktops, black-box, with `salsa-dev testenv vnc`, `salsa-dev probe desktop` and
# fake RFB servers (fake_rfb.py).
# - None and VNC authentication open and draw a 1024x768 first frame within 5 s, with one epoch and
#   the server's cursor; `vnc connected` says which security type, and the size.
# - A wrong password, and a password-only server with no password_ref, are auth_failed; a target
#   with a password_ref on a None server opens; a closed port is target_unreachable.
# - RFB 3.2 (3.3 and 3.7 are supported) and a VeNCrypt-only server (whose one sub-type is TLSVnc's
#   anonymous TLS: the X.509 ones are supported) are target_unsupported.
# - A rect outside the framebuffer, or an encoding Salsa didn't ask for, ends the session with
#   `error` before any frame reaches the client, and `rfb protocol violation` is logged.
# - The target going away is target_closed; Close is client_closed.
# - The password is nowhere in the server's log.
# - The testenv cleans up after itself: its directory and its X display are gone after SIGTERM.
set -euo pipefail
source "$REPO_ROOT/checks/24-vnc-desktop/lib.sh"
C=$REPO_ROOT/checks/24-vnc-desktop
FAKES=()
trap 'for f in "${FAKES[@]}"; do kill "$f" 2>/dev/null || true; done; cleanup24' EXIT

fake_start() { # MODE VAR: sets VAR to the fake server's port. Not in a $(...) subshell, where
  # FAKES would lose the pid and the server outlive the check.
  python3 -I "$C/fake_rfb.py" "$1" "$W/fake-$1.port" >"$W/fake-$1.log" 2>&1 &
  FAKES+=("$!")
  wait_for 5 test -s "$W/fake-$1.port" || fail "the fake RFB server ($1) didn't start"
  printf -v "$2" '%s' "$(cat "$W/fake-$1.port")"
}

# The password: 10 characters, of which VNC uses 8. Never a process's argument: printf is a builtin.
PW=$(head -c 30 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 10)
[[ ${#PW} == 10 ]] || fail "couldn't make a password"
(
  umask 077
  printf '%s\n' "$PW" >"$W/vnc-password"
)

vnc_start A
vnc_start B --password-file "$W/vnc-password"
jq -e '.password == false and .width == 1024 and .height == 768 and (.display | test("^:[0-9]+$"))' "$A_OUT" >/dev/null ||
  fail "testenv A's JSON: $(cat "$A_OUT")"
jq -e '.password == true' "$B_OUT" >/dev/null || fail "testenv B's JSON: $(cat "$B_OUT")"
fake_start old-version OLD
fake_start vencrypt-only VENC
fake_start bad-rect BADRECT
fake_start bad-encoding BADENC
closed_port CLOSED

{
  vnc_toml dev-vnc "$A_PORT"
  vnc_toml dev-vnc-pw "$B_PORT" vnc-b-password
  vnc_toml dev-vnc-wrong "$B_PORT" vnc-b-wrong
  vnc_toml dev-vnc-nopw "$B_PORT"
  vnc_toml dev-vnc-extra "$A_PORT" vnc-a-extra
  vnc_toml dev-vnc-closed "$CLOSED"
  vnc_toml vnc-old "$OLD"
  vnc_toml vnc-vencrypt "$VENC"
  vnc_toml vnc-bad-rect "$BADRECT"
  vnc_toml vnc-bad-encoding "$BADENC"
} >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"
secret vnc-b-password dev-vnc-pw "$PW"
secret vnc-b-wrong dev-vnc-wrong "wrong-password-1"
secret vnc-a-extra dev-vnc-extra "unused-password"

# opened NAME SECURITY: probe NAME opened a 1024x768 desktop, drew, closed with Close, and its
# adapter logged `vnc connected` with SECURITY.
opened() {
  local name=$1 sid
  [[ $RC == 0 ]] || fail "$name: the probe exited $RC: $(tail -c 600 "$W/$name.err")"
  jq -e '.error == null and (.first_frame_ms | type == "number" and . <= 5000) and .surface == [1024, 768]
      and .frames >= 1 and .epochs == 1 and .cursor_shapes >= 1 and .closed == "client_closed"' \
    "$W/$name.json" >/dev/null || fail "$name: $(cat "$W/$name.json")"
  sid=$(jq -r .session_id "$W/$name.json")
  log_has 'vnc connected' "$(regex_quote "$sid")" "security=\"?$2\"?( |$)" 'width=1024' 'height=768' ||
    fail "$name: no 'vnc connected' line with $sid, security=$2, width=1024 and height=768"
}
refused() { # NAME CODE
  [[ $RC == 0 ]] || fail "$1: the probe exited $RC, want the open refused with $2: $(cat "$W/$1.json") $(tail -c 600 "$W/$1.err")"
  jq -e --arg c "$2" '.error == $c and .session_id == null' "$W/$1.json" >/dev/null || fail "$1: $(cat "$W/$1.json"), want error $2"
}

desktop none dev-vnc
opened none none
desktop pw dev-vnc-pw
opened pw vnc
desktop extra dev-vnc-extra
opened extra none

desktop wrong dev-vnc-wrong --expect-error auth_failed
refused wrong auth_failed
desktop nopw dev-vnc-nopw --expect-error auth_failed
refused nopw auth_failed
desktop closed dev-vnc-closed --expect-error target_unreachable
refused closed target_unreachable
desktop old vnc-old --expect-error target_unsupported
refused old target_unsupported
desktop venc vnc-vencrypt --expect-error target_unsupported
refused venc target_unsupported

# A violation after Opened: the session ends with `error`, and nothing of the bad update was drawn.
for t in bad-rect bad-encoding; do
  desktop "$t" "vnc-$t"
  [[ $RC == 0 ]] || fail "$t: the probe exited $RC: $(tail -c 600 "$W/$t.err")"
  jq -e '.error == null and .first_frame_ms == null and .frames == 0 and .closed == "error"' "$W/$t.json" >/dev/null ||
    fail "$t: $(cat "$W/$t.json"), want the session closed with error and no frame"
  sid=$(jq -r .session_id "$W/$t.json")
  log_has 'rfb protocol violation' "$(regex_quote "$sid")" || fail "$t: no 'rfb protocol violation' line for $sid"
done

# The target going away, between messages. hold_desktop returns at Opened, while x11vnc is still
# sending its first update: stopped inside it, the server leaves a message cut short, which is a
# protocol violation and `error`, not the target closing. So the session has its first whole frame
# first; the screen is still after it, and x11vnc sends nothing more.
hold_desktop H dev-vnc 30000
first_frame() {
  curl -sS -k "$SALSA_URL/api/dev/sessions/$H_SID/stats" 2>/dev/null | jq -e '.frames >= 1' >/dev/null
}
wait_for 10 first_frame || fail "the held session has no frame 10 s after it opened"
vnc_stop A || fail "testenv A didn't stop within 10 s of SIGTERM"
probe_done H 15 || fail "the held session didn't end within 15 s of its target going away"
jq -e '.closed == "target_closed"' "$W/H.json" >/dev/null || fail "after the target went away: $(cat "$W/H.json")"

# The testenv cleaned up: its directory, its X display and its x11vnc.
[[ ! -e $A_DIR ]] || fail "testenv A left $A_DIR behind"
n=${A_DISPLAY#:}
wait_for 5 test ! -e "/tmp/.X11-unix/X$n" || fail "testenv A's X display $A_DISPLAY is still there"
for f in /proc/[0-9]*/cmdline; do
  if tr '\0' ' ' <"$f" 2>/dev/null | grep -qE -- "-display $A_DISPLAY( |$)"; then
    fail "a process for $A_DISPLAY is still running: $(tr '\0' ' ' <"$f")"
  fi
done

# The password reached no log line: neither the vault's value nor the 8 bytes VNC uses.
if grep -qF -- "${PW:0:8}" "$SALSA_STATE/stderr"; then fail "the VNC password is in salsa serve's log"; fi
echo ok
