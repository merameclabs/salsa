#!/usr/bin/env bash
# Gate 27: `salsa frame`'s RDP surfaces against FreeRDP's decoders (T8). It builds freerdp_oracle.c
# against the dev shell's FreeRDP, replays each recorded graphics stream with `salsa-dev gfx replay
# --ops`, and has the oracle decode the same payloads and compare every surface: byte for byte where
# only lossless codecs drew, within 50 dB and 8 a channel where Progressive did.
#
# Without arguments, the gate's streams:
# 1. testdata/rdp/gfx/windows-clearcodec.sgfx: three ClearCodec payloads from Windows Server 2025;
#    its picture also has its pinned SHA-256;
# 2. a recording of the Planar testenv while its xterm is typed in and scrolled;
# 3. a recording of the Progressive testenv under the same.
#
# With arguments, those recordings instead, such as one of a real Windows server:
#   nix develop -c bash checks/27-rdp-windows-codecs/differential.sh win1-probe/gfx.sgfx
# It prints the oracle's line for each surface, and needs release builds of salsa and salsa-dev.
set -euo pipefail
REPO_ROOT=${REPO_ROOT:-$(git rev-parse --show-toplevel)}
export REPO_ROOT
source "$REPO_ROOT/checks/27-rdp-windows-codecs/lib.sh"
trap cleanup27 EXIT
[[ -x $DEV ]] || fail "$DEV is missing: cargo build --release"
oracle_build

compare() { # NAME FILE: replays FILE with --ops and runs the oracle; the oracle's lines go to stdout
  replay "$1" "$2" --ops "$W/$1.ops"
  [[ $RC == 0 ]] || fail "$1: salsa-dev gfx replay exited $RC: $(tail -c 600 "$W/$1.err") $(head -c 400 "$W/$1.json")"
  jq -e '.ended == "end" and .detail == null and (.messages >= 1)' "$W/$1.json" >/dev/null ||
    fail "$1: the replay didn't reach the recording's end: $(head -c 600 "$W/$1.json")"
  [[ -s $W/$1.ops/ops.txt ]] || fail "$1: --ops wrote no ops.txt"
  grep -q '^end ' "$W/$1.ops/ops.txt" || fail "$1: ops.txt has no end line: $(tail -n 3 "$W/$1.ops/ops.txt")"
  oracle "$1" "$W/$1.ops"
  cat "$W/$1.oracle"
  [[ $RC == 0 ]] ||
    fail "$1: FreeRDP's decoders don't give salsa frame's surfaces (exit $RC): $(tail -n 5 "$W/$1.oracle") $(tail -c 400 "$W/$1.oracle.err")"
}

ops_count() { # NAME PREFIX: the lines of NAME's ops.txt that start with PREFIX
  grep -c "^$2" "$W/$1.ops/ops.txt" || true
}

if (($# > 0)); then
  n=0
  for file in "$@"; do
    [[ -f $file ]] || fail "$file is missing"
    n=$((n + 1))
    echo "== $file"
    compare "arg$n" "$file"
    jq -c '{messages, frames: .gfx.frames, codecs: .gfx.codecs, commands: .gfx.commands, desktop}' "$W/arg$n.json"
  done
  echo ok
  exit 0
fi

# --- 1. Windows' ClearCodec ---------------------------------------------------------------------------
FIXTURE=testdata/rdp/gfx/windows-clearcodec.sgfx
PICTURE=03ab3e3927b9610e2b3586f4795479af616d1305fc6fdf3741d1704d5dbc3090
[[ -f $FIXTURE ]] || fail "$FIXTURE is missing"
compare win "$FIXTURE"
jq -e --arg sha "$PICTURE" '.picture == {"width": 1280, "height": 800, "sha256": $sha}
    and .gfx.codecs == {"clearcodec": 3} and .desktop == {"width": 1280, "height": 800}' "$W/win.json" >/dev/null ||
  fail "win: the fixture's picture or codecs: $(jq -c '{picture, codecs: .gfx.codecs, desktop}' "$W/win.json")"
[[ $(ops_count win 'codec clearcodec ') == 3 && $(ops_count win 'codec ') == 3 ]] ||
  fail "win: ops.txt doesn't hold exactly three clearcodec payloads: $(grep -c . "$W/win.ops/ops.txt") lines"
grep -Eq '^surface 1 1280x800 lossless: 0 of 1024000 pixels differ, .*: ok$' "$W/win.oracle" ||
  fail "win: the oracle didn't compare surface 1 as lossless: $(cat "$W/win.oracle")"

# --- 2 and 3. The testenvs, under typing and scrolling ---------------------------------------------------
rdp_start A
rdp_start P --codec progressive
{
  rdp_toml dev-rdp "$A_PORT" "$A_CERT" rdp-pw "$A_USER"
  rdp_toml dev-rdp-progressive "$P_PORT" "$P_CERT" prog-pw "$P_USER"
} >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"
secret rdp-pw dev-rdp "$A_PASSWORD"
secret prog-pw dev-rdp-progressive "$P_PASSWORD"

record() { # NAME ENV TARGET: probes TARGET for 5 s with --record while ENV's xterm is busy
  local pid
  (sleep 1 && busy "$2") &
  pid=$!
  rdp_probe "$1" "$3" --seconds 5 --record
  wait "$pid" || fail "$1: typing into the testenv failed"
  [[ $RC == 0 ]] || fail "$1: salsa rdp probe exited $RC: $(tail -c 600 "$W/$1.err") $(head -c 400 "$W/$1.json")"
}

record planar A dev-rdp
compare lossless "$W/planar.d/gfx.sgfx"
# The typing and scrolling changed the screen in many frames; the idle repaints were dropped.
(($(ops_count lossless 'codec planar ') >= 8)) ||
  fail "planar: only $(ops_count lossless 'codec planar ') Planar payloads were replayed, want at least 8"
[[ $(ops_count lossless 'codec ') == "$(ops_count lossless 'codec planar ')" ]] ||
  fail "planar: the Planar testenv sent another codec: $(cut -d' ' -f1-2 "$W/lossless.ops/ops.txt" | sort | uniq -c)"
grep -Eq '^surface [0-9]+ 1024x768 lossless: 0 of 786432 pixels differ, .*: ok$' "$W/lossless.oracle" ||
  fail "planar: the oracle didn't compare a 1024x768 surface as lossless: $(cat "$W/lossless.oracle")"

record progressive P dev-rdp-progressive
compare lossy "$W/progressive.d/gfx.sgfx"
(($(ops_count lossy 'codec progressive ') >= 60)) ||
  fail "progressive: only $(ops_count lossy 'codec progressive ') Progressive payloads were replayed, want at least 60"
grep -Eq '^surface [0-9]+ 1024x768 progressive: .*: ok$' "$W/lossy.oracle" ||
  fail "progressive: the oracle didn't compare a 1024x768 surface as progressive: $(cat "$W/lossy.oracle")"
echo ok
