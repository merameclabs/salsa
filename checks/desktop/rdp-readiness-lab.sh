#!/usr/bin/env bash
# Stored readiness on the lab's hosts: what `salsa rdp probe` stores of each real host, and what a
# person's passthrough session of it then runs, against what gate 42's matrix
# (docs/reports/m2-interop.json) found of the same hosts.
#
#   REPO_ROOT=$PWD nix develop -c bash checks/desktop/rdp-readiness-lab.sh DIR [CELL...]
#
# With the release salsa and salsa-dev. DIR is a state directory the lab's interop matrix made; each CELL
# (all of DIR's targets that are matrix cells, by default) is a target of it. It works on a copy of
# DIR in RAM, so DIR keeps no readiness. For each cell:
# - `salsa rdp probe CELL --profile video --epoch`, then `--epoch` (Text): the last `stored for
#   CELL:` line is the cell's row below. Windows never resets in-channel (2016 doesn't answer the
#   re-advertise, 2019 and later end the probe's session after it: both store no), a host with
#   the AVC444ModePreferred policy (-gpo) sends H.264, GNOME resets as Video alone, and xrdp 0.9
#   draws without the graphics pipeline.
# - Then a `salsa serve --dev` with `[rdp] h264_decoder` on that state, and a passthrough opener
#   (`salsa-dev probe desktop`) at Open.scale 100 and at 200, each away and shown again:
#   - the Video profile for a -gpo host at either scale, and for a host that allows AVC without
#     sending it (the other Windows, GNOME) at 200 alone; else Text;
#   - the session opens over the graphics pipeline (its confirmed caps), not as a legacy host's;
#   - forced Epochs in-channel (`in-channel`) where the host reset as the session's profile
#     (GNOME at 200), and by ARC reconnects (`reconnect`) where it didn't (every Windows, GNOME at
#     100): the page sent to V comes back to passthrough at a forced Epoch, re-advertised
#     in-channel or reconnected, never both. Where it reconnects, its salsa frame is then killed
#     (SIGKILL), and the display restarts at another reconnect while the page stays on passthrough;
#   - xrdp: served as V (legacy), whatever the opener asked.
# It prints each probe's stored line and each session's profile, Epochs and egresses, then
# `rdp-readiness-lab: ok`, or fails at the first that isn't as above.
set -euo pipefail
: "${REPO_ROOT:?set REPO_ROOT to the repository}"
export SALSA_BIN=${SALSA_BIN:-$REPO_ROOT/target/release/salsa}
export SALSA_DEV_BIN=${SALSA_DEV_BIN:-$REPO_ROOT/target/release/salsa-dev}
source "$REPO_ROOT/checks/36-h-264-passthrough-and-the/lib.sh"
trap cleanup36 EXIT

[[ $# -ge 1 ]] || fail "usage: rdp-readiness-lab.sh STATE_DIR [CELL...]"
[[ -f $1/salsa.db ]] || fail "$1 isn't a state directory (it has no salsa.db)"
DIR=$1
shift
ram_state
cp -a "$DIR/." "$SALSA_STATE/"
if [[ $# -gt 0 ]]; then
  CELLS=("$@")
else
  mapfile -t CELLS < <("$SALSA_BIN" target list --json --state-dir "$SALSA_STATE" </dev/null |
    jq -r '.targets[] | .name | select(test("^(server20(16|19|22|25)(-gpo)?|gnome|xrdp)$"))')
fi
[[ ${#CELLS[@]} -gt 0 ]] || fail "$DIR has no matrix cell's target"

# The stored line each cell's two probes end with (a regex on what follows `stored for CELL: `).
NO_RESET='epoch as text: no in-channel reset; epoch as video: no in-channel reset'
stored_want() { # CELL
  case $1 in
    server20??-gpo) echo "video allowed, H.264 sent; $NO_RESET" ;;
    server20??) echo "video allowed, no H.264 seen; $NO_RESET" ;;
    gnome) echo 'video allowed, no H.264 seen; epoch as text: no in-channel reset; epoch as video: reset in-channel' ;;
    xrdp) echo 'its host draws without the graphics pipeline \(its sessions are full, served as V\)' ;;
    *) fail "no expectation for $1: a cell of the matrix (server2016…server2025[-gpo], gnome, xrdp)" ;;
  esac
}

# The profile and Epochs a passthrough opener of CELL gets at Open.scale SCALE: `PROFILE MODE`.
session_want() { # CELL SCALE
  case $1 in
    server20??-gpo) echo "video reconnect" ;;
    server20??) if [[ $2 -ge 200 ]]; then echo "video reconnect"; else echo "text reconnect"; fi ;;
    gnome) if [[ $2 -ge 200 ]]; then echo "video in-channel"; else echo "text reconnect"; fi ;;
  esac
}

# The order: as Video first, then as Text. 12 s each, as the matrix's epoch probes: the re-advertise
# goes at half of it. A probe's exit says how its session ended, which differs by host (2019 and
# later end it after the re-advertise); what it stored is what is checked.
probe_stores() { # CELL NAME [ARGS...]
  local cell=$1 name=$2
  shift 2
  (cd "$W" && "$SALSA_BIN" rdp probe "$cell" --epoch --seconds 12 --out "$W/$name.d" \
    --state-dir "$SALSA_STATE" "$@") >"$W/$name.out" 2>"$W/$name.err" </dev/null || true
  # Empty when it stored nothing (a host that didn't answer): the caller says so, with why.
  { grep -E "^stored for $cell: " "$W/$name.out" || true; } | tail -n 1
}
for cell in "${CELLS[@]}"; do
  want=$(stored_want "$cell")
  line=$(probe_stores "$cell" "$cell-video" --profile video)
  echo "$cell, --profile video --epoch: ${line:-(nothing stored)}"
  [[ -n $line ]] || fail "$cell's Video probe stored nothing: $(tail -c 600 "$W/$cell-video.err")"
  line=$(probe_stores "$cell" "$cell-text")
  echo "$cell, --epoch: ${line:-(nothing stored)}"
  [[ -n $line ]] || fail "$cell's Text probe stored nothing: $(tail -c 600 "$W/$cell-text.err")"
  [[ $line =~ ^stored\ for\ $cell:\ $want$ ]] ||
    fail "$cell stored '${line#stored for "$cell": }', want /$want/ ($W/$cell-text.d/report.json: $(jq -c '{ended, epoch}' "$W/$cell-text.d/report.json" 2>/dev/null))"
done

# --- A person's passthrough sessions ------------------------------------------------------------------------
video_rdp_toml >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"
n=0
for cell in "${CELLS[@]}"; do
  for scale in 100 200; do
    n=$((n + 1))
    name=S$n
    # Away at 2 s, shown at 4 s; an in-channel Epoch brings the page back within about 2 s of that
    # (gate 42's epochs.sh), a reconnect within a few more, and then the restart's. Its stats are
    # read while it is open.
    pt_hold "$name" "$cell" 45000 --scale "$scale" --away-at-ms 2000 --show-at-ms 4000 \
      --end-file "$W/$name.end"
    sid_var=${name}_SID
    sid=${!sid_var}
    if [[ $cell == xrdp ]]; then
      probe_done "$name" 40 || fail "$cell at $scale: the probe didn't end"
      jq_at "$W/$name.json" '.error == null and .egresses == ["v"]' ||
        fail "$cell at $scale: not served as V: $(jq -c '{error, egresses}' "$W/$name.json")"
      echo "$cell at scale $scale: egresses $(jq -c .egresses "$W/$name.json") (legacy)"
      continue
    fi
    read -r profile mode <<<"$(session_want "$cell" "$scale")"
    sleep 1
    stats_at "${name}a" "$sid"
    jq_at "$W/${name}a.json" ".video.profile == \"$profile\" and .gfx.profile == \"$profile\" and .video.epochs.mode == \"$mode\" and .gfx.caps != null and .legacy == null" ||
      fail "$cell at $scale: want $profile over GFX, epochs $mode: $(jq -c '{profile: .video.profile, gfx: (.gfx | {caps, profile, avc, codecs}), legacy, epochs: .video.epochs}' "$W/${name}a.json")"
    if [[ $mode == in-channel ]]; then
      returned() {
        stats_at "${name}b" "$sid" && jq_at "$W/${name}b.json" '.video.epochs.forced == 1
          and .video.primary.attached == true and .gfx.resets == 1 and .gfx.reconnects == 0'
      }
      wait_for 12 returned || fail "$cell at $scale: no return at a forced Epoch: $(epochs_json "$W/${name}b.json")"
      touch "$W/$name.end"
      probe_done "$name" 40 || fail "$cell at $scale: the probe didn't end"
      jq_at "$W/$name.json" '.error == null and .egresses == ["passthrough", "v", "passthrough"]' ||
        fail "$cell at $scale: the probe's egresses: $(jq -c '{error, egresses}' "$W/$name.json")"
    elif [[ $mode == reconnect ]]; then
      returned() {
        stats_at "${name}b" "$sid" && jq_at "$W/${name}b.json" '.video.epochs.forced == 1
          and .video.primary.attached == true and .gfx.reconnects == 1 and .gfx.readvertises == 0'
      }
      wait_for 40 returned || fail "$cell at $scale: no return at an ARC reconnect: $(jq -c '{epochs: .video.epochs, gfx: (.gfx | {reconnects, resets, readvertises})}' "$W/${name}b.json")"
      # The probe counts an egress at its first picture: a still desktop's comes with the
      # Epoch's repaint, which the page takes before salsa frame is killed and the session ends.
      sleep 3
      frame=$(pgrep -f "[f]rame --session $sid" | head -n 1)
      [[ -n $frame ]] || fail "$cell at $scale: no salsa frame for $sid"
      kill -KILL "$frame"
      restarted() {
        stats_at "${name}c" "$sid" && jq_at "$W/${name}c.json" '.video.restart.restarts == 1
          and .gfx.reconnects == 2 and .video.primary.attached == true'
      }
      wait_for 40 restarted || fail "$cell at $scale: salsa frame's restart didn't reconnect: $(jq -c '{restart: .video.restart, gfx: (.gfx | {reconnects, resets})}' "$W/${name}c.json")"
      sleep 3
      touch "$W/$name.end"
      probe_done "$name" 60 || fail "$cell at $scale: the probe didn't end"
      jq_at "$W/$name.json" '.error == null and .egresses == ["passthrough", "v", "passthrough"]' ||
        fail "$cell at $scale: the probe's egresses: $(jq -c '{error, egresses}' "$W/$name.json")"
    else
      # 6 s after it was shown again: still on V, and nothing re-advertised.
      sleep 9
      stats_at "${name}b" "$sid"
      jq_at "$W/${name}b.json" '.video.epochs.forced == 0 and .video.epochs.returning == true
        and .video.primary == null and .gfx.readvertises == 0' ||
        fail "$cell at $scale: not on V with nothing re-advertised: $(epochs_json "$W/${name}b.json")"
      touch "$W/$name.end"
      probe_done "$name" 40 || fail "$cell at $scale: the probe didn't end"
      jq_at "$W/$name.json" '.error == null and .egresses == ["passthrough", "v"]' ||
        fail "$cell at $scale: the probe's egresses: $(jq -c '{error, egresses}' "$W/$name.json")"
    fi
    echo "$cell at scale $scale: $profile, epochs $mode, codecs $(jq -c '.gfx.codecs | keys' "$W/${name}a.json"), egresses $(jq -c .egresses "$W/$name.json")"
  done
done
echo "rdp-readiness-lab: ok"
