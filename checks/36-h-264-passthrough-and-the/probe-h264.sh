#!/usr/bin/env bash
# Gate 36: H.264 from the reference machine's hosts through `salsa rdp probe`, black-box. `salsa
# serve --dev` only makes the state directory, as gate 27's probe.sh does: the probe opens no
# session. Three testenvs, each with the colour patches and a typed line:
#   A  --codec avc420 --gfx-reset   the patched shadow server sends AVC420 to a GFX 10 client
#   B  --codec avc444               the stock one sends AVC444v2
#   P  --codec progressive          a host with no AVC on, which declines it
# - The testenv: --codec avc420 without --gfx-reset is refused, naming --gfx-reset; A's and B's JSON
#   name their codecs.
# - A, --profile video --record: the host allows AVC; AVC420 alone, with an IDR and the codec
#   string; salsa frame's picture (the Model in the probe) within 33 dB of the X screen, the colour
#   patches right; the recording replays (--profile video) to the same frames and picture.
# - A, --profile text: AVC_DISABLED, so the host falls back to Planar; the picture is the X screen.
# - B, --profile video: AVC444v2; the main view's picture within 33 dB, the patches right.
# - P, --profile video: the host declines AVC (gfx.avc false); Progressive only.
# - The summaries (no --json) say which.
# - The final line gives av's and bv's PSNR in dB (`av 37.1 dB, bv 36.4 dB`), the H264-decode decide
#   line's evidence.
set -euo pipefail
source "$REPO_ROOT/checks/36-h-264-passthrough-and-the/lib.sh"
trap cleanup36 EXIT

# --- The testenv ------------------------------------------------------------------------------------------
[[ -x ${SALSA_SHADOW_GFX_RESET:-} ]] ||
  fail "SALSA_SHADOW_GFX_RESET ('${SALSA_SHADOW_GFX_RESET:-}') isn't an executable: run the gate inside nix develop"
RC=0
printf 'x\n' >"$W/norst.pw"
timeout 20 "$DEV" testenv rdp --codec avc420 --password-file "$W/norst.pw" --json \
  >"$W/norst.json" 2>"$W/norst.err" </dev/null || RC=$?
((RC != 0 && RC != 124)) || fail "testenv rdp --codec avc420 ran without --gfx-reset (exit $RC)"
grep -q -- '--gfx-reset' "$W/norst.err" ||
  fail "testenv rdp --codec avc420's refusal doesn't name --gfx-reset: $(head -c 400 "$W/norst.err")"

rdp_start A --codec avc420 --gfx-reset
rdp_start B --codec avc444
rdp_start P --codec progressive
jq -e '.codec == "avc420" and .gfx_reset == true' "$A_OUT" >/dev/null || fail "testenv A's JSON: $(cat "$A_OUT")"
jq -e '.codec == "avc444"' "$B_OUT" >/dev/null || fail "testenv B's JSON: $(cat "$B_OUT")"
{
  rdp_toml dev-rdp-a "$A_PORT" "$A_CERT" a-pw "$A_USER"
  rdp_toml dev-rdp-b "$B_PORT" "$B_CERT" b-pw "$B_USER"
  rdp_toml dev-rdp-p "$P_PORT" "$P_CERT" p-pw "$P_USER"
} >"$W/rdp.toml"
salsa_start --config "$W/rdp.toml"
secret a-pw dev-rdp-a "$A_PASSWORD"
secret b-pw dev-rdp-b "$B_PASSWORD"
secret p-pw dev-rdp-p "$P_PASSWORD"

for env in A B P; do
  patches_on "$env"
  x11 "$env" xdotool mousemove 100 100
  x11 "$env" xdotool type --delay 20 "echo h264-$env"
  x11 "$env" xdotool key Return
done
for env in A B P; do wait_for 10 still "$env" || fail "testenv $env's screen didn't settle"; done

# The probe's picture against the X screen: at least 33 dB, and both colour patches within ±6. Each
# probe's dB goes into PSNRS, which the final line prints (the H264-decode decide line reads bv's).
PSNRS=""
h264_picture_ok() { # PROBE ENV
  local png="$W/$1.d/desktop.png" db rgb wh
  [[ -s $png ]] || fail "$1: no desktop.png"
  db=$(psnr_png "$png" "$2") || fail "$1: the PSNR failed"
  python3 -I -c 'import sys; sys.exit(0 if float(sys.argv[1]) >= 33 else 1)' "$db" ||
    fail "$1: the picture is $db dB against testenv $2's X screen, under 33"
  PSNRS+="${PSNRS:+, }$1 $db dB"
  rgb=$(mktemp "$W/$1-rgb.XXXXXX")
  wh=$(png_rgb "$png" "$rgb")
  patches_match "$rgb" "${wh%% *}" "$2" || fail "$1: the colour patches don't match testenv $2's (above)"
}

# --- A: AVC420, the Video profile -------------------------------------------------------------------------
rdp_probe av dev-rdp-a --seconds 4 --profile video --record
[[ $RC == 0 ]] || fail "av: salsa rdp probe exited $RC: $(tail -c 600 "$W/av.err") $(head -c 400 "$W/av.json")"
jq -e '.ended == "time" and .detail == null and .profile == "video" and .gfx.profile == "video"
    and .gfx.avc == true and (.gfx.codecs | keys) == ["avc420"] and .gfx.codecs.avc420 >= 1
    and .gfx.h264.idr >= 1 and .gfx.h264.views >= .gfx.codecs.avc420 and .gfx.h264.sps >= 1
    and (.gfx.h264.codec | test("^avc1\\.42c0[0-9a-f]{2}$"))' "$W/av.json" >/dev/null ||
  fail "av: the report: $(jq -c '{ended, detail, profile, gfx: (.gfx | {profile, avc, codecs, h264})}' "$W/av.json" | head -c 1200)"
h264_picture_ok av A
replay avr "$W/av.d/gfx.sgfx" --profile video
[[ $RC == 0 ]] || fail "avr: gfx replay exited $RC: $(tail -c 600 "$W/avr.err")"
jq -e --slurpfile p "$W/av.json" '$p[0] as $probe | .ended == "end" and .detail == null
    and .gfx.frames == $probe.gfx.frames and .gfx.h264.views == $probe.gfx.h264.views
    and .picture == $probe.picture' "$W/avr.json" >/dev/null ||
  fail "avr: the replay differs: $(jq -c '{ended, detail, frames: .gfx.frames, picture}' "$W/avr.json" | head -c 600) against $(jq -c '{frames: .gfx.frames, picture}' "$W/av.json")"

# --- A: the Text profile ----------------------------------------------------------------------------------
rdp_probe at dev-rdp-a --seconds 3
[[ $RC == 0 ]] || fail "at: salsa rdp probe exited $RC: $(tail -c 600 "$W/at.err")"
jq -e '.profile == "text" and .gfx.profile == "text" and .gfx.avc == false
    and (.gfx.codecs | keys) == ["planar"] and .gfx.h264.views == 0' "$W/at.json" >/dev/null ||
  fail "at: the report: $(jq -c '{profile, gfx: (.gfx | {profile, avc, codecs, h264})}' "$W/at.json" | head -c 1000)"
want=$(xwd_rgb A) || fail "xwd failed on testenv A"
got=$(jq -r '"\(.picture.width) \(.picture.height) \(.picture.sha256)"' "$W/at.json")
[[ $got == "$want" ]] || fail "at: Planar's picture ($got) isn't the X screen ($want)"

# --- B: AVC444v2, the main view ---------------------------------------------------------------------------
rdp_probe bv dev-rdp-b --seconds 4 --profile video
[[ $RC == 0 ]] || fail "bv: salsa rdp probe exited $RC: $(tail -c 600 "$W/bv.err")"
jq -e '.gfx.avc == true and (.gfx.codecs | keys) == ["avc444v2"] and .gfx.codecs.avc444v2 >= 1
    and .gfx.h264.idr >= 1' "$W/bv.json" >/dev/null ||
  fail "bv: the report: $(jq -c '{gfx: (.gfx | {avc, codecs, h264})}' "$W/bv.json" | head -c 1000)"
h264_picture_ok bv B

# --- P: a host that declines AVC --------------------------------------------------------------------------
rdp_probe pv dev-rdp-p --seconds 3 --profile video
[[ $RC == 0 ]] || fail "pv: salsa rdp probe exited $RC: $(tail -c 600 "$W/pv.err")"
jq -e '.profile == "video" and .gfx.avc == false and (.gfx.codecs | keys) == ["progressive"]' "$W/pv.json" >/dev/null ||
  fail "pv: the report: $(jq -c '{profile, gfx: (.gfx | {avc, codecs})}' "$W/pv.json" | head -c 1000)"

# --- The summaries ----------------------------------------------------------------------------------------
summary() { # NAME TARGET [ARGS...]
  local name=$1 target=$2
  shift 2
  (cd "$W" && "$SALSA_BIN" rdp probe "$target" --out "$W/$name.d" --state-dir "$SALSA_STATE" "$@") \
    >"$W/$name.txt" 2>"$W/$name.err" </dev/null || fail "$name: salsa rdp probe failed: $(tail -c 400 "$W/$name.err")"
}
summary sv dev-rdp-a --seconds 2 --profile video
grep -qx 'profile: video (the host allows AVC)' "$W/sv.txt" || fail "sv's summary: $(cat "$W/sv.txt")"
grep -q '^h264: avc1\.' "$W/sv.txt" || fail "sv's summary has no h264 line: $(cat "$W/sv.txt")"
summary st dev-rdp-a --seconds 2
grep -qx 'profile: text' "$W/st.txt" || fail "st's summary: $(cat "$W/st.txt")"
summary sp dev-rdp-p --seconds 2 --profile video
grep -qx 'profile: video (the host declined AVC)' "$W/sp.txt" || fail "sp's summary: $(cat "$W/sp.txt")"
echo "ok: the probe's profiles on AVC420, AVC444v2 and a host that declines; salsa frame's pictures against the X screen: $PSNRS"
