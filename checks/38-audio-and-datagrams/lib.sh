# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 38's helpers, on top of gate 37's (`holds`, `stats_ok`, `ended_clean`), which sit on gates
# 29's, 26's (rdp testenvs), 25's (`dev_stats`), 24's (vnc testenvs, `x11`, `desktop`,
# `hold_desktop`, `probe_done`), 09's and 05's (`wait_for`):
#
#   audio_env                       starts the rdp testenv R with --audio and the vnc testenv V, and
#                                   salsa serve with dev-rdp and dev-vnc on them (dev-rdp's password
#                                   in the vault); sets FIFO, R's audio_fifo
#   tone ARGS...                    `salsa-dev tone --out $FIFO ARGS` in the background; killed at exit
#   pointer_at NAME X Y             true when testenv NAME's X pointer is at (X, Y)
#   dgram_hex CHANNEL FLAGS PAYLOAD one SWP frame as hex: the channel and flags as given, and the
#                                   payload's length as a varint
#   cleanup38                       the EXIT trap: the tones, then gate 29's cleanup
source "$REPO_ROOT/checks/37-keyboard-layouts-ime-and-keyboard/lib.sh"

TONES=()
FIFO=""

audio_env() {
  rdp_start R --audio
  vnc_start V
  {
    vnc_toml dev-vnc "$V_PORT"
    rdp_toml dev-rdp "$R_PORT" "$R_CERT" dev-rdp-pw "$R_USER"
  } >"$W/salsa.toml"
  salsa_start --config "$W/salsa.toml"
  secret dev-rdp-pw dev-rdp "$R_PASSWORD"
  FIFO=$(jq -r '.audio_fifo // empty' "$R_OUT")
  [[ -n $FIFO && -p $FIFO ]] ||
    fail "testenv rdp --audio printed no audio_fifo that is a FIFO: $(cat "$R_OUT")"
  jq -e '.gfx_reset == true' "$R_OUT" >/dev/null ||
    fail "testenv rdp --audio didn't run the patched shadow server (gfx_reset): $(cat "$R_OUT")"
}

tone() { # ARGS...
  "$DEV" tone --out "$FIFO" "$@" >"$W/tone.out" 2>&1 &
  TONES+=("$!")
}

pointer_at() { # NAME X Y
  local out
  out=$(x11 "$1" xdotool getmouselocation --shell 2>/dev/null) || return 1
  grep -qx "X=$2" <<<"$out" && grep -qx "Y=$3" <<<"$out"
}

dgram_hex() { # CHANNEL FLAGS PAYLOAD_HEX
  python3 -I -c '
import sys
def varint(n):
    if n < 64:
        return bytes([n])
    if n < 16384:
        return bytes([0x40 | n >> 8, n & 0xFF])
    return bytes([0x80 | n >> 24, n >> 16 & 0xFF, n >> 8 & 0xFF, n & 0xFF])
payload = bytes.fromhex(sys.argv[3])
print((varint(int(sys.argv[1])) + bytes([int(sys.argv[2])]) + varint(len(payload)) + payload).hex())
' "$1" "$2" "$3"
}

cleanup38() {
  local p
  for p in "${TONES[@]}"; do kill "$p" 2>/dev/null || true; done
  cleanup29
}
