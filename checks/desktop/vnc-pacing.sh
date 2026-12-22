#!/usr/bin/env bash
# VNC pacing's two extensions, black-box: `salsa-dev testenv vnc --server tigervnc` behind a vnc
# target, `salsa-dev probe desktop` as a person's page, and x11vnc, which has neither, beside it.
# - TigerVNC's Xvnc has ContinuousUpdates and Fence: the session answers its fences and enables
#   continuous updates, and from then on the screen's changes (a command typed into the xterm,
#   whose output scrolls it) come as updates the session never asked for: its frames grow, and
#   its requests don't.
# - x11vnc is paced by requests, as before: every frame is a request's answer.
set -euo pipefail
source "$REPO_ROOT/checks/26-rdp-desktop/lib.sh"
trap cleanup26 EXIT

vnc_start T --server tigervnc
vnc_start X
{
  vnc_toml tiger "$T_PORT"
  vnc_toml x11vnc "$X_PORT"
} >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"

stats_are() { # SESSION JQ: the session's dev stats match
  dev_stats "$1" "$W/stats-pacing.json" && jq -e "$2" "$W/stats-pacing.json" >/dev/null
}
stats_now() { jq -c '{frames, pacing}' "$W/stats-pacing.json" 2>/dev/null; }
ended() { # NAME: the hold ends at its end file
  : >"$W/$1.end"
  probe_done "$1" 15 || fail "$1: the probe didn't end: $(tail -c 400 "$W/$1.err")"
  jq -e '.error == null' "$W/$1.json" >/dev/null || fail "$1: $(jq -c '{error, closed}' "$W/$1.json")"
}
# Output that scrolls the xterm for a while, then a file that says it was all typed and run.
SCROLL='seq 1 400; touch scrolled'

# --- TigerVNC: continuous updates, and its fences answered ------------------------------------------------
hold_desktop P tiger 20000 --end-file "$W/P.end"
wait_for 5 stats_are "$P_SID" '.pacing.continuous == true and .pacing.fences >= 1' ||
  fail "TigerVNC's session enabled no continuous updates, or answered no fence: $(stats_now)"
REQUESTS=$(jq .pacing.requests "$W/stats-pacing.json")
FRAMES=$(jq .frames "$W/stats-pacing.json")
x11 T xdotool mousemove 100 100 type --delay 5 "$SCROLL"
x11 T xdotool key Return
wait_for 10 test -f "$T_DIR/scrolled" || fail "the xterm on TigerVNC ran no command: $(command ls "$T_DIR")"
# The scroll's pictures came (ten frames at the very least), with no request for any of them.
wait_for 5 stats_are "$P_SID" ".frames >= $FRAMES + 10" || fail "TigerVNC's updates didn't come: $FRAMES frames, then $(stats_now)"
stats_are "$P_SID" ".pacing.requests == $REQUESTS and .pacing.continuous == true and .pacing.link_holds == 0" ||
  fail "TigerVNC's session asked for updates it gets unasked ($REQUESTS requests before): $(stats_now)"
ended P

# --- x11vnc: requests --------------------------------------------------------------------------------------
hold_desktop Q x11vnc 20000 --end-file "$W/Q.end"
wait_for 5 stats_are "$Q_SID" '.frames >= 1' || fail "x11vnc's session drew nothing: $(stats_now)"
x11 X xdotool mousemove 100 100 type --delay 5 "$SCROLL"
x11 X xdotool key Return
wait_for 10 test -f "$X_DIR/scrolled" || fail "the xterm on x11vnc ran no command: $(command ls "$X_DIR")"
# x11vnc polls its screen, and a scroll is a frame or two of it.
wait_for 5 stats_are "$Q_SID" '.frames >= 2' || fail "x11vnc's updates didn't come: $(stats_now)"
stats_are "$Q_SID" '.pacing.continuous == false and .pacing.continuous_starts == 0 and .pacing.fences == 0
  and .pacing.requests >= .frames' || fail "x11vnc's session isn't paced by its requests: $(stats_now)"
ended Q
if log_has 'rfb protocol violation'; then fail "the server's log has an rfb protocol violation"; fi
echo "VNC pacing: TigerVNC's updates come unasked, with its fences answered; x11vnc's are each a request's answer"
