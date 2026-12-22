#!/usr/bin/env bash
# VNC server coverage: VNC servers beyond x11vnc, black-box, with `salsa-dev testenv vnc
# --server tigervnc`, `salsa-dev probe desktop` and the dev stats.
# - TigerVNC's Xvnc with VNC authentication and with none, in RFB 3.8 and in 3.3 (its
#   -Protocol3.3): each opens a 1024x768 desktop and draws a first frame within 5 s, and the
#   adapter's `vnc connected` names the security type and the RFB version. A wrong password is
#   auth_failed in both versions. A password under 8 bytes, which `salsa secret set` takes for a
#   desktop's account (a Mac's can be that short), opens one too.
# - TigerVNC sends a person's session Tight, which Salsa asks a person's server for first (VNC Tight:
#   lossless, no JPEG quality level), and the picture the gateway composes from it equals the X
#   server's own screenshot (xwd), byte for byte, in 3.8 and in 3.3. So does x11vnc's.
# - Tight's lossless forms: with a still, smooth picture (smooth_x11.py) beside the xterm, TigerVNC's
#   rects and x11vnc's include fill, palette and copy, and the pictures still equal xwd's. Neither
#   sends the gradient filter (TigerVNC's encoder and libvncserver's TurboVNC-derived one don't use
#   it): the adapter's tests hold it. An agent's session still asks for ZRLE first: gate 30's
#   open.sh holds x11vnc's observation to xwd, and the adapter's tests hold ZRLE's every form.
set -euo pipefail
source "$REPO_ROOT/checks/26-rdp-desktop/lib.sh"
trap cleanup26 EXIT

PW=$(head -c 30 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 8)
[[ ${#PW} == 8 ]] || fail "couldn't make a password"
SHORT_PW=$(head -c 30 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 5)
[[ ${#SHORT_PW} == 5 ]] || fail "couldn't make a short password"
(
  umask 077
  printf '%s\n' "$PW" >"$W/vnc-password"
  printf '%s\n' "$SHORT_PW" >"$W/vnc-short-password"
)

vnc_start T --server tigervnc --password-file "$W/vnc-password"
vnc_start N --server tigervnc
vnc_start O --server tigervnc --rfb 3.3 --password-file "$W/vnc-password"
vnc_start P --server tigervnc --rfb 3.3
vnc_start X
vnc_start S --server tigervnc --password-file "$W/vnc-short-password"
jq -e '.server == "tigervnc" and .rfb == "3.8" and .password == true and .width == 1024 and .height == 768' "$T_OUT" >/dev/null ||
  fail "testenv T's JSON: $(cat "$T_OUT")"
jq -e '.server == "tigervnc" and .rfb == "3.3" and .password == true' "$O_OUT" >/dev/null ||
  fail "testenv O's JSON: $(cat "$O_OUT")"
jq -e '.server == "tigervnc" and .rfb == "3.3" and .password == false' "$P_OUT" >/dev/null ||
  fail "testenv P's JSON: $(cat "$P_OUT")"
jq -e '.server == "x11vnc" and .rfb == "3.8" and .password == false' "$X_OUT" >/dev/null ||
  fail "testenv X's JSON: $(cat "$X_OUT")"
[[ ! -e "$T_DIR/passwd" ]] || [[ $(stat -c %a "$T_DIR/passwd") == 600 ]] || fail "TigerVNC's password file isn't 0600"
if grep -rqF -- "$PW" "$T_DIR" "$O_DIR" 2>/dev/null; then
  fail "the password is in a testenv's files in the clear"
fi

{
  vnc_toml tiger "$T_PORT" tiger-password
  vnc_toml tiger-none "$N_PORT"
  vnc_toml tiger-33 "$O_PORT" tiger-33-password
  vnc_toml tiger-33-none "$P_PORT"
  vnc_toml tiger-wrong "$T_PORT" tiger-wrong
  vnc_toml tiger-33-wrong "$O_PORT" tiger-33-wrong
  vnc_toml x11vnc "$X_PORT"
  vnc_toml tiger-short "$S_PORT" tiger-short-password
} >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"
secret tiger-password tiger "$PW"
secret tiger-33-password tiger-33 "$PW"
secret tiger-wrong tiger-wrong "wrong-pw"
secret tiger-33-wrong tiger-33-wrong "wrong-pw"
secret tiger-short-password tiger-short "$SHORT_PW"

# opened NAME SECURITY RFB: probe NAME opened a 1024x768 desktop, drew, closed with Close, and its
# adapter logged `vnc connected` with SECURITY and RFB.
opened() {
  local name=$1 sid
  [[ $RC == 0 ]] || fail "$name: the probe exited $RC: $(tail -c 600 "$W/$name.err")"
  jq -e '.error == null and (.first_frame_ms | type == "number" and . <= 5000) and .surface == [1024, 768]
      and .frames >= 1 and .epochs == 1 and .closed == "client_closed"' \
    "$W/$name.json" >/dev/null || fail "$name: $(cat "$W/$name.json")"
  sid=$(jq -r .session_id "$W/$name.json")
  log_has 'vnc connected' "$(regex_quote "$sid")" "security=\"?$2\"?( |$)" "rfb=\"?$(regex_quote "$3")\"?( |$)" \
    'width=1024' 'height=768' ||
    fail "$name: no 'vnc connected' line with $sid, security=$2, rfb=$3 and the size"
}
refused() { # NAME CODE
  [[ $RC == 0 ]] || fail "$1: the probe exited $RC, want the open refused with $2: $(cat "$W/$1.json") $(tail -c 600 "$W/$1.err")"
  jq -e --arg c "$2" '.error == $c and .session_id == null' "$W/$1.json" >/dev/null || fail "$1: $(cat "$W/$1.json"), want error $2"
}

desktop tiger tiger
opened tiger vnc 3.8
desktop tiger-none tiger-none
opened tiger-none none 3.8
desktop tiger-33 tiger-33
opened tiger-33 vnc 3.3
desktop tiger-33-none tiger-33-none
opened tiger-33-none none 3.3
desktop tiger-short tiger-short
opened tiger-short vnc 3.8
desktop wrong tiger-wrong --expect-error auth_failed
refused wrong auth_failed
desktop wrong-33 tiger-33-wrong --expect-error auth_failed
refused wrong-33 auth_failed

# The picture: something on each screen, then held sessions over V, whose composed picture is
# compared with xwd's once the screen is still. The rects that drew it were Tight's. On T and X, a
# still, smooth picture too (a gradient in each colour), which no palette holds.
for env in T O X; do
  x11 "$env" xdotool mousemove 300 200
  x11 "$env" xdotool type --delay 10 "echo tight-$env-$(printf '%s' {a..z})"
  x11 "$env" xdotool key Return
done
smooth_on() { # ENV: draws on its root window, beside the xterm
  local display_var="${1}_DISPLAY"
  python3 -I "$REPO_ROOT/checks/desktop/smooth_x11.py" "${!display_var#:}" 600 400 320 240 || fail "couldn't draw on testenv $1"
}
smooth_on T
smooth_on X
same_tight() { # NAME TARGET ENV [JQ]
  local sid_var="${1}_SID" probe_var="${1}_PROBE" sid
  hold_desktop "$1" "$2" 30000 --egress v
  sid=${!sid_var}
  wait_for 15 same_picture "$3" "$sid" ||
    fail "$1: the gateway's picture ($(picture "$3" "$sid" || echo none)) isn't the X screen ($(xwd_rgb "$3"))"
  dev_stats "$sid" "$W/$1-stats.json"
  jq -e '.rects.tight >= 1 and .rects.zrle == 0 and .rects.raw == 0' "$W/$1-stats.json" >/dev/null ||
    fail "$1: not drawn by Tight: $(jq -c .rects "$W/$1-stats.json")"
  jq -e "${4:-true}" "$W/$1-stats.json" >/dev/null ||
    fail "$1: Tight's forms aren't $4: $(jq -c .tight "$W/$1-stats.json")"
  kill -TERM "${!probe_var}" 2>/dev/null || true
}
same_tight HT tiger T '.tight.fill >= 1 and .tight.palette >= 1 and .tight.copy >= 1'
same_tight HO tiger-33 O
same_tight HX x11vnc X '.tight.fill >= 1 and .tight.palette >= 1 and .tight.copy >= 1'
echo "VNC servers: TigerVNC 3.8 and 3.3, with and without VNC authentication (a 5-byte password too), and Tight from TigerVNC and x11vnc (fill, palette and copy), each picture xwd's"
