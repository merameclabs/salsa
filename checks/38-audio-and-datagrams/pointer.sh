#!/usr/bin/env bash
# Gate 38: the pointer on datagrams, black-box, with `salsa-dev probe desktop --pointer` and
# `--raw-datagram` on the vnc testenv, whose X pointer `xdotool` reads. The edge's rule is the same
# for every desktop, so vnc stands for rdp too. Each step goes 100 ms after the one before
# (--pointer-gap-ms), so a datagram never overtakes the stream here.
# - Motion datagrams move the pointer, and the dev stats' `input` counts them.
# - A datagram that isn't past a stream Pointer's seq, or whose buttons aren't those held, is
#   dropped as stale and moves nothing.
# - A datagram after a press, with the press's buttons, moves the pointer.
# - A datagram that breaks the form or the rules closes the connection with 4000; one of exactly
#   1,000 bytes doesn't.
# - Over WSS the numbered Pointers ride the stream and still move it; a datagram step is refused.
set -euo pipefail
source "$REPO_ROOT/checks/38-audio-and-datagrams/lib.sh"
trap cleanup38 EXIT
vnc_start V
vnc_toml dev-vnc "$V_PORT" >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"
T=(--transport webtransport)

input_is() { # SESSION DATAGRAMS STALE SEQ
  stats_ok "$1" ".input.pointer_datagrams == $2 and .input.pointer_stale == $3 and .input.pointer_seq == $4"
}

# --- Motion on datagrams -------------------------------------------------------------------------------
hold_desktop M dev-vnc 4000 "${T[@]}" --pointer 200,150,0,1,datagram --pointer 300,250,0,2,datagram
wait_for 5 pointer_at V 300 250 || fail "M: the X pointer isn't at (300, 250): $(x11 V xdotool getmouselocation)"
wait_for 5 input_is "$M_SID" 2 0 2 || fail "M's input: $(jq -c .input "$W/stats-kb.json" 2>/dev/null)"
ended_clean M

# --- Not past the stream's seq: stale ------------------------------------------------------------------
hold_desktop S dev-vnc 4000 "${T[@]}" --pointer 100,100,0,5,stream --pointer 400,400,0,4,datagram
wait_for 5 input_is "$S_SID" 0 1 5 || fail "S's input: $(jq -c .input "$W/stats-kb.json" 2>/dev/null)"
pointer_at V 100 100 || fail "S: a stale datagram moved the pointer: $(x11 V xdotool getmouselocation)"
ended_clean S

# --- Buttons that aren't held: stale, and nothing pressed ----------------------------------------------
hold_desktop B dev-vnc 4000 "${T[@]}" --pointer 120,120,0,1,stream --pointer 220,220,1,2,datagram
wait_for 5 input_is "$B_SID" 0 1 1 || fail "B's input: $(jq -c .input "$W/stats-kb.json" 2>/dev/null)"
pointer_at V 120 120 || fail "B: a datagram with a button moved the pointer: $(x11 V xdotool getmouselocation)"
ended_clean B

# --- After a press, motion with its buttons; then the release ------------------------------------------
hold_desktop P dev-vnc 4000 "${T[@]}" --pointer 140,140,1,1,stream --pointer 180,140,1,2,datagram \
  --pointer 180,140,0,3,stream
wait_for 5 input_is "$P_SID" 1 0 3 || fail "P's input: $(jq -c .input "$W/stats-kb.json" 2>/dev/null)"
pointer_at V 180 140 || fail "P: the X pointer isn't at (180, 140): $(x11 V xdotool getmouselocation)"
ended_clean P

# --- Datagrams that break the form or the rules: 4000 --------------------------------------------------
# A Pointer's fields (x 10, y 10, buttons 0, seq 10), after its message type (01).
P_BASE=01010a02010a03010005010a
refused() { # NAME HEX WHAT
  desktop "$1" dev-vnc "${T[@]}" --hold-ms 3000 --raw-datagram "$2" --expect-close 4000
  ((RC == 0)) || fail "$3 didn't close the connection with 4000 (exit $RC): $(tail -c 400 "$W/$1.err")"
}
refused R1 "$(dgram_hex 1 0 02010161020101)" "a KeySym datagram"
refused R2 "$(dgram_hex 3 0 01010a)" "a datagram on channel 3"
refused R3 "$(dgram_hex 1 0 0101010a02010a03010004010105010a)" "a Pointer datagram with a wheel"
refused R4 "$(dgram_hex 1 0 0101010a02010a030100)" "a Pointer datagram without seq"
refused R5 "$(dgram_hex 1 1 "01$P_BASE")" "a datagram with a flag set"
# An unknown tag 15, which decoders ignore, pads the Pointer: a whole datagram of 1,001 bytes,
# then one of exactly 1,000.
pad() { python3 -I -c 'import sys; n = int(sys.argv[1]); print("0f" + bytes([0x40 | n >> 8, n & 0xFF]).hex() + "00" * n)' "$1"; }
big=$(dgram_hex 1 0 "01${P_BASE}$(pad 981)")
((${#big} == 2002)) || fail "the 1,001-byte datagram is $((${#big} / 2)) bytes"
refused R6 "$big" "a datagram of 1,001 bytes"
fits=$(dgram_hex 1 0 "01${P_BASE}$(pad 980)")
((${#fits} == 2000)) || fail "the 1,000-byte datagram is $((${#fits} / 2)) bytes"
hold_desktop K dev-vnc 4000 "${T[@]}" --raw-datagram "$fits"
wait_for 5 pointer_at V 10 10 || fail "K: a 1,000-byte motion datagram didn't move the pointer"
wait_for 5 input_is "$K_SID" 1 0 10 || fail "K's input: $(jq -c .input "$W/stats-kb.json" 2>/dev/null)"
ended_clean K

# --- Over WSS ------------------------------------------------------------------------------------------
hold_desktop Q dev-vnc 4000 --pointer 260,200,0,1,stream --pointer 270,210,0,2,stream
wait_for 5 pointer_at V 270 210 || fail "Q over WSS: the X pointer isn't at (270, 210)"
wait_for 5 input_is "$Q_SID" 0 0 2 || fail "Q's input: $(jq -c .input "$W/stats-kb.json" 2>/dev/null)"
ended_clean Q
desktop X dev-vnc --hold-ms 1000 --pointer 1,1,0,1,datagram
((RC != 0)) || fail "probe desktop sent a datagram step over WSS"
echo ok
