#!/usr/bin/env bash
# Gate 39: DISP end to end, black-box, with `salsa-dev testenv rdp --resize` (TigerVNC's Xvnc and
# the patched shadow server's DISP), a stock rdp testenv, a vnc testenv and `salsa-dev probe
# desktop`. The resizable testenv has one X screen, which keeps the size each session leaves, so
# each step opens at the size the last one left.
# - At connect: a host that kept its own size gets the size and scale the client opened with, as
#   one layout, and the shadow server logs the scale it got in the core data.
# - Mid-session: an open at the screen's size sends no layout; a Resize sends one, with its scale.
# - A burst of Resizes: one layout in flight, then the newest; the sizes between are never sent.
# - A host without DISP keeps its size, and the session goes on; so does a vnc session.
set -euo pipefail
source "$REPO_ROOT/checks/39-display-control-and-hidpi/lib.sh"
trap cleanup38 EXIT
resize_env

screen_is R 1024 768 || fail "testenv rdp --resize's X screen is '$(screen R)', want 1024 768"

# --- At connect: the size and scale the client asked for -----------------------------------------------
log_mark
hold_desktop A dev-rdp 6000 --size 1280x720 --scale 150
wait_for 10 screen_is R 1280 720 || fail "A: R's X screen is '$(screen R)', want 1280 720"
wait_for 10 stats_ok "$A_SID" '.disp.ready == true and .disp.sent == 1 and .disp.answered == 1
    and .disp.timed_out == 0 and .disp.in_flight == false
    and .disp.desktop == {"width": 1280, "height": 720, "scale": 150}
    and .disp.wanted == {"width": 1280, "height": 720, "scale": 150}' ||
  fail "A's disp: $(jq -c .disp "$W/stats-kb.json" 2>/dev/null)"
(($(marked_count 'salsa-disp: client scale 150 device 140') >= 1)) ||
  fail "A: the shadow server didn't log the core data's scale 150 and device 140: $(tail -n 20 "$R_LOG")"
(($(marked_count 'salsa-disp: layout 1280x720 scale 150') == 1)) ||
  fail "A: want one 'layout 1280x720 scale 150' line: $(grep -F 'salsa-disp:' "$R_LOG" | tail -n 10)"
(($(marked_count 'salsa-disp: resized to 1280x720') == 1)) ||
  fail "A: want one 'resized to 1280x720' line: $(grep -F 'salsa-disp:' "$R_LOG" | tail -n 10)"
ended_clean A
jq -e '.sizes | length >= 1 and (.[-1] | .width == 1280 and .height == 720)' "$W/A.json" >/dev/null ||
  fail "A's probe saw sizes $(jq -c .sizes "$W/A.json")"

# --- Mid-session: a Resize with a scale ------------------------------------------------------------------
log_mark
hold_desktop B dev-rdp 6000 --size 1280x720 --resize 1600x900@200
wait_for 10 screen_is R 1600 900 || fail "B: R's X screen is '$(screen R)', want 1600 900"
wait_for 10 stats_ok "$B_SID" '.disp.sent == 1 and .disp.answered == 1 and .disp.timed_out == 0
    and .disp.desktop == {"width": 1600, "height": 900, "scale": 200}' ||
  fail "B's disp: $(jq -c .disp "$W/stats-kb.json" 2>/dev/null)"
(($(marked_count 'salsa-disp: layout 1600x900 scale 200') == 1)) ||
  fail "B: want one 'layout 1600x900 scale 200' line: $(grep -F 'salsa-disp:' "$R_LOG" | tail -n 10)"
(($(marked_count 'salsa-disp: layout 1280x720') == 0)) ||
  fail "B opened at the screen's size, and still sent a layout of it"
ended_clean B
jq -e '.resizes | length == 1 and (.[0] | .width == 1600 and .height == 900 and .scale == 200
    and (.shown_ms | type == "number"))' "$W/B.json" >/dev/null ||
  fail "B's probe: $(jq -c .resizes "$W/B.json")"

# --- A burst: one layout in flight, then the newest ------------------------------------------------------
# 2 ms apart: the patched shadow server answers a layout in 45-55 ms on the reference machine, so
# at 10 ms apart (a 40 ms burst) the answer to the first could come before the last had reached the
# adapter, which then rightly sent the newest it had (1400x700) as the second layout. 2 ms keeps the
# whole burst inside one wait, which is what this step proves.
log_mark
hold_desktop C dev-rdp 6000 --size 1600x900 --resize-gap-ms 2 --resize 1100x700@100 \
  --resize 1200x700@100 --resize 1300x700@100 --resize 1400x700@100 --resize 1500x800@100
wait_for 10 screen_is R 1500 800 || fail "C: R's X screen is '$(screen R)', want 1500 800"
wait_for 10 stats_ok "$C_SID" '.disp.sent <= 2 and .disp.in_flight == false and .disp.timed_out == 0
    and .disp.desktop == {"width": 1500, "height": 800, "scale": 100}' ||
  fail "C's disp: $(jq -c .disp "$W/stats-kb.json" 2>/dev/null)"
for w in 1200 1300 1400; do
  (($(marked_count "salsa-disp: layout ${w}x700") == 0)) ||
    fail "C: a size between the first and the newest was sent: $(grep -F 'salsa-disp: layout' "$R_LOG" | tail -n 10)"
done
ended_clean C

# --- A host without DISP keeps its size --------------------------------------------------------------------
s0=$(screen S)
# As scancodes, as gates 26, 33 and 37 type into an rdp desktop: as a keysym, '>' needs Shift, and
# a key the adapter can't type unshifted goes as a Unicode event, which FreeRDP's X11 shadow server
# doesn't implement (it logs "not implemented" and drops it).
hold_desktop D dev-rdp-stock 5000 --size 1280x720 --resize 1600x900@100 --scancodes \
  --type 'echo stock-resize > d.txt'
wait_for 10 holds "$S_DIR/d.txt" 'stock-resize' ||
  fail "D: typing didn't reach the stock desktop's shell: $(cat "$S_DIR/d.txt" 2>/dev/null)"
stats_ok "$D_SID" '.disp.ready == false and .disp.sent == 0 and .disp.caps == null' ||
  fail "D's disp on a host without DISP: $(jq -c .disp "$W/stats-kb.json" 2>/dev/null)"
[[ $(screen S) == "$s0" ]] || fail "the stock testenv's screen changed from '$s0' to '$(screen S)'"
ended_clean D

# --- A vnc session keeps its size ----------------------------------------------------------------------------
v0=$(screen V)
hold_desktop E dev-vnc 5000 --resize 1600x900@100 --type 'echo vnc-resize > e.txt'
wait_for 10 holds "$V_DIR/e.txt" 'vnc-resize' ||
  fail "E: typing didn't reach the vnc desktop's shell: $(cat "$V_DIR/e.txt" 2>/dev/null)"
[[ $(screen V) == "$v0" ]] || fail "the vnc testenv's screen changed from '$v0' to '$(screen V)'"
ended_clean E
echo ok
