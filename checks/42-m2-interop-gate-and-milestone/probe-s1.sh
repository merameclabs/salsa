#!/usr/bin/env bash
# Gate 42: what `salsa rdp probe` records for S1, black-box. `salsa serve --dev` runs
# only to make the state directory the probe reads, as gate 35's probe-epoch.sh does.
# - R (patched, Planar), its xterm typed in all along, --window: the window's fields, the hold a
#   quarter of the way in, at least one frame unacknowledged, frames again after the release; no LC
#   or POC counts on a host with no H.264. Its summary line.
# - --window with --epoch, and --epoch-profile without --epoch: refused, as usage errors.
# - A (patched, AVC420), asked as Text, --epoch --epoch-profile video: the confirm allows AVC, the
#   host resets, and H.264 follows. --epoch alone: asked as Text, AVC_DISABLED kept. The summary.
# - B (stock, AVC444), --profile video: each AVC444 payload counted by its LC, each SPS by its POC
#   type.
set -euo pipefail
source "$REPO_ROOT/checks/35-egress-transitions-and-epochs/lib.sh"
TYPER=""
# shellcheck disable=SC2086  # a pid or empty
trap 'kill $TYPER 2>/dev/null || true; cleanup35' EXIT

rdp_start R --gfx-reset
rdp_start A --codec avc420 --gfx-reset
rdp_start B --codec avc444
{
  rdp_toml dev-rdp-r "$R_PORT" "$R_CERT" r-pw "$R_USER"
  rdp_toml dev-rdp-a "$A_PORT" "$A_CERT" a-pw "$A_USER"
  rdp_toml dev-rdp-b "$B_PORT" "$B_CERT" b-pw "$B_USER"
} >"$W/rdp.toml"
salsa_start --config "$W/rdp.toml"
secret r-pw dev-rdp-r "$R_PASSWORD"
secret a-pw dev-rdp-a "$A_PASSWORD"
secret b-pw dev-rdp-b "$B_PASSWORD"

# R's screen changes all the time: a loop types into its xterm.
x11 R xdotool mousemove 100 100
(
  while :; do
    x11 R xdotool type --delay 40 "echo window-probe "
    x11 R xdotool key Return
  done
) >/dev/null 2>&1 &
TYPER=$!

# --- R: --window ------------------------------------------------------------------------------------------
rdp_probe w dev-rdp-r --seconds 8 --window
[[ $RC == 0 ]] || fail "w: salsa rdp probe exited $RC: $(tail -c 600 "$W/w.err") $(head -c 400 "$W/w.json")"
jq -e '.ended == "time" and .detail == null and .epoch == null
    and (.window.held_at_ms | type == "number" and . >= 1900 and . <= 3500)
    and (.window.held_ms | type == "number" and . > 0 and . <= 3200)
    and (.window.w | type == "number" and . >= 1 and . == floor)
    and (.window.stalled | type == "boolean")
    and (.window.resumed_ms | type == "number" and . >= 0 and . <= 3000)
    and .gfx.h264.lc == {"both": 0, "main": 0, "aux": 0}
    and .gfx.h264.poc_types == {"0": 0, "1": 0, "2": 0}' "$W/w.json" >/dev/null ||
  fail "w: the report: $(jq -c '{ended, detail, epoch, window, h264: .gfx.h264}' "$W/w.json" | head -c 1200)"
RC=0
(cd "$W" && "$SALSA_BIN" rdp probe dev-rdp-r --seconds 6 --window --out "$W/ws.d" --state-dir "$SALSA_STATE") \
  >"$W/ws.txt" 2>"$W/ws.err" </dev/null || RC=$?
[[ $RC == 0 ]] || fail "ws: salsa rdp probe --window exited $RC: $(tail -c 400 "$W/ws.err")"
grep -Eq '^window: [0-9]+ frames unacknowledged(, then the host waited| in [0-9]+ ms, and the host didn.t wait)(, resumed in [0-9]+ ms|, no frame after the release)$' "$W/ws.txt" ||
  fail "the --window summary: $(cat "$W/ws.txt")"

# --- Usage errors -----------------------------------------------------------------------------------------
usage() { # NAME FLAG... : clap refuses the flags (exit 2), naming the first one
  local name=$1
  shift
  RC=0
  (cd "$W" && "$SALSA_BIN" rdp probe dev-rdp-r --seconds 2 "$@" --out "$W/$name.d" --state-dir "$SALSA_STATE") \
    >"$W/$name.txt" 2>"$W/$name.err" </dev/null || RC=$?
  [[ $RC == 2 ]] || fail "$name: salsa rdp probe $* exited $RC, want 2 (a usage error): $(tail -c 400 "$W/$name.err")"
  grep -q -- "$1" "$W/$name.err" || fail "$name: the usage error doesn't name $1: $(tail -c 400 "$W/$name.err")"
}
usage we --window --epoch
usage ep --epoch-profile video

kill "$TYPER" 2>/dev/null || true
TYPER=""

# --- A: changed flags on a re-advertise -------------------------------------------------------------------
rdp_probe f dev-rdp-a --seconds 6 --epoch --epoch-profile video
[[ $RC == 0 ]] || fail "f: salsa rdp probe exited $RC: $(tail -c 600 "$W/f.err") $(head -c 400 "$W/f.json")"
jq -e '.ended == "time" and .profile == "text"
    and .epoch.profile == "video" and .epoch.avc == true and .epoch.reset == true
    and .gfx.avc == true and .gfx.h264.views >= 1 and (.gfx.codecs.avc420 // 0) >= 1' "$W/f.json" >/dev/null ||
  fail "f: asked as video: $(jq -c '{ended, detail, profile, epoch, gfx: (.gfx | {avc, codecs, h264})}' "$W/f.json" | head -c 1200)"
rdp_probe g dev-rdp-a --seconds 4 --epoch
[[ $RC == 0 ]] || fail "g: salsa rdp probe exited $RC: $(tail -c 600 "$W/g.err") $(head -c 400 "$W/g.json")"
jq -e '.ended == "time" and .epoch.profile == "text" and .epoch.avc == false and .epoch.reset == true
    and .gfx.h264.views == 0' "$W/g.json" >/dev/null ||
  fail "g: asked as text again: $(jq -c '{ended, detail, epoch, gfx: (.gfx | {avc, codecs, h264})}' "$W/g.json" | head -c 1200)"
RC=0
(cd "$W" && "$SALSA_BIN" rdp probe dev-rdp-a --seconds 4 --epoch --epoch-profile video --out "$W/fs.d" \
  --state-dir "$SALSA_STATE") >"$W/fs.txt" 2>"$W/fs.err" </dev/null || RC=$?
[[ $RC == 0 ]] || fail "fs: salsa rdp probe exited $RC: $(tail -c 400 "$W/fs.err")"
grep -Eq '^epoch: reset in-channel \(10\.[3-7]\), repainted in [0-9]+ ms; asked as video: the confirm allows AVC$' "$W/fs.txt" ||
  fail "the --epoch-profile summary: $(cat "$W/fs.txt")"

# --- B: the LC mix and the POC types ----------------------------------------------------------------------
rdp_probe l dev-rdp-b --seconds 4 --profile video
[[ $RC == 0 ]] || fail "l: salsa rdp probe exited $RC: $(tail -c 600 "$W/l.err") $(head -c 400 "$W/l.json")"
jq -e '((.gfx.codecs.avc444 // 0) + (.gfx.codecs.avc444v2 // 0)) as $n
    | .ended == "time" and $n >= 1
    and (.gfx.h264.lc | keys) == ["aux", "both", "main"] and (.gfx.h264.lc | add) == $n
    and (.gfx.h264.poc_types | keys) == ["0", "1", "2"] and .gfx.h264.sps >= 1
    and (.gfx.h264.poc_types | add) == .gfx.h264.sps' "$W/l.json" >/dev/null ||
  fail "l: the LC and POC counts: $(jq -c '{ended, detail, codecs: .gfx.codecs, h264: .gfx.h264}' "$W/l.json" | head -c 1200)"
echo ok
