#!/usr/bin/env bash
# Gate 41: `salsa-dev rec picture`, the player's oracle, black-box, with salsa serve --dev and a vnc
# testenv V as dev-vnc. VNC's display stream is lossless (zstd-raw), so a recording's last picture
# is the X screen's, byte for byte, while the screen stays as it was.
# - At the recording's duration: the X screen's size and the SHA-256 of its RGB bytes (gate 26's
#   xwd_rgb), and --rgb writes exactly those bytes.
# - At 0, before the first frame: frame_ms, width, height and sha256 are null.
# - A recording that isn't in the spool: exit 1.
set -euo pipefail
source "$REPO_ROOT/checks/26-rdp-desktop/lib.sh"
source "$REPO_ROOT/checks/41-desktop-recording-playback/lib.sh"
trap cleanup26 EXIT

vnc_start V
vnc_toml dev-vnc "$V_PORT" >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"

desktop pic dev-vnc --type 'echo picture-check' --hold-ms 1500
[[ $RC == 0 ]] || fail "the probe exited $RC: $(tail -c 600 "$W/pic.err")"
SID=$(jq -r .session_id "$W/pic.json")
wait_for 10 complete_rec "$SID" || fail "the recording isn't complete: $(cat "$W/verify-$SID.json" 2>/dev/null)"
D=$(jq -r .duration_ms "$W/verify-$SID.json")

# The X screen, still: two reads 300 ms apart agree.
x1=$(xwd_rgb V)
sleep 0.3
x2=$(xwd_rgb V)
[[ $x1 == "$x2" ]] || fail "the X screen is still changing: $x1, then $x2"
read -r xw xh xsha <<<"$x1"

# `salsa-dev rec picture` of SID at AT_MS: its JSON in $W/NAME.json, its status in RC.
rec_picture() { # NAME AT_MS [ARGS...]
  local name=$1 at=$2
  shift 2
  RC=0
  "$DEV" rec picture --state-dir "$SALSA_STATE" --recording "$SID" --at-ms "$at" "$@" \
    >"$W/$name.json" 2>"$W/$name.err" || RC=$?
}

rec_picture last "$D" --rgb "$W/last.rgb"
[[ $RC == 0 ]] || fail "rec picture --at-ms $D exited $RC: $(tail -c 400 "$W/last.err")"
jq -e --arg id "$SID" --argjson d "$D" --argjson w "$xw" --argjson h "$xh" --arg sha "$xsha" '
  .recording == $id and .at_ms == $d and (.frame_ms | type == "number") and .frame_ms <= $d
  and .width == $w and .height == $h and .sha256 == $sha' "$W/last.json" >/dev/null ||
  fail "rec picture at the end: $(cat "$W/last.json"); the X screen is ${xw}x${xh} $xsha"
size=$(stat -c %s "$W/last.rgb")
((size == xw * xh * 3)) || fail "--rgb wrote $size bytes, want $((xw * xh * 3))"
[[ $(sha256sum "$W/last.rgb" | cut -d' ' -f1) == "$xsha" ]] || fail "--rgb's bytes aren't the picture's"
echo "ok: the picture at the end is the X screen's (${xw}x${xh} $xsha)"

rec_picture first 0
[[ $RC == 0 ]] || fail "rec picture --at-ms 0 exited $RC: $(tail -c 400 "$W/first.err")"
jq -e '.at_ms == 0 and .frame_ms == null and .width == null and .height == null and .sha256 == null' \
  "$W/first.json" >/dev/null || fail "rec picture at 0: $(cat "$W/first.json")"

RC=0
"$DEV" rec picture --state-dir "$SALSA_STATE" --recording s-000000000000000000000000 --at-ms 0 \
  >"$W/none.json" 2>"$W/none.err" || RC=$?
[[ $RC == 1 ]] || fail "rec picture of a recording that isn't there exited $RC, want 1"
echo ok
