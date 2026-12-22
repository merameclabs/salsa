# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 36's helpers, on top of gate 35's (`typed`, `stats_later`, `stats_wait`, `epochs_json`),
# which sit on gates 34's to 00's (`rdp_start` NAME [ARGS…] whose args go to `salsa-dev testenv
# rdp`, `rdp_toml`, `salsa_start`, `salsa_stop`, `secret`, `rdp_probe`, `replay`, `pt_hold`,
# `hold_desktop`, `probe_done`, `stats_at`, `composite_of`, `picture`, `x11`, `xwd_rgb`, `xwd_file`,
# `psnr`, `still`, `video_on`, `video_off`, `jq_at`, `keep_awake`, `let_sleep`, `wait_for`, `alive`,
# `fail`):
#
#   patches_on NAME               opens the two colour patches on testenv NAME's display (flat
#                                 xterms: #e0e0e0 at the bottom right, #ff0000 at the top right) and
#                                 waits until its screen is still
#   png_rgb PNG OUT               writes an 8-bit RGB PNG's pixels to OUT (rows top to bottom); prints
#                                 `WIDTH HEIGHT`
#   patches_match RGB WIDTH NAME  true when, for both patches, the mean of each channel over the 16x16
#                                 block at the centre of the patch's window in the RGB file is within ±6
#                                 of the same block's in testenv NAME's X screen; else prints both
#   psnr_png PNG NAME             the RGB PSNR, in dB, of PNG against testenv NAME's X screen
#   video_rdp_toml                a Video server's [rdp] table: the decoder
#   stable_picture NAME SESSION   salsa frame's picture of SESSION as `WIDTH HEIGHT SHA256`, once two
#                                 reads 300 ms apart agree (10 s at most)
#   cleanup36                     the EXIT trap: the patches, then gate 35's
source "$REPO_ROOT/checks/35-egress-transitions-and-epochs/lib.sh"
C36="$REPO_ROOT/checks/36-h-264-passthrough-and-the"
PATCH_PIDS=()

patches_on() { # NAME
  x11 "$1" xterm -T salsa-patch-grey -bg '#e0e0e0' -geometry 24x6-0-0 -e sleep 600 >/dev/null 2>&1 </dev/null &
  PATCH_PIDS+=("$!")
  x11 "$1" xterm -T salsa-patch-red -bg '#ff0000' -geometry 24x6-0+0 -e sleep 600 >/dev/null 2>&1 </dev/null &
  PATCH_PIDS+=("$!")
  wait_for 10 patches_mapped "$1" || fail "testenv $1's colour patches didn't map"
  # No window manager runs, so the testenv's own xterm gets the focus back by hand (gate 34's
  # video_off does the same after ffplay), and typing still reaches its shell.
  shell_focus "$1" || fail "testenv $1's xterm didn't take the focus back"
  wait_for 10 still "$1" || fail "testenv $1's screen didn't still after the patches"
}

shell_focus() { # NAME: the focus to the testenv's own xterm, the XTerm window that isn't a patch
  local id
  for id in $(x11 "$1" xdotool search --class XTerm 2>/dev/null); do
    case $(x11 "$1" xdotool getwindowname "$id" 2>/dev/null) in
      salsa-patch-*) ;;
      *) x11 "$1" xdotool windowfocus --sync "$id" >/dev/null 2>&1 && return 0 ;;
    esac
  done
  return 1
}

patches_mapped() { # NAME
  x11 "$1" xdotool search --name salsa-patch-grey >/dev/null 2>&1 &&
    x11 "$1" xdotool search --name salsa-patch-red >/dev/null 2>&1
}

png_rgb() { # PNG OUT
  python3 -I "$C36/png_rgb.py" "$1" "$2"
}

# The centre of patch window TITLE on testenv NAME, as `CX CY`.
patch_centre() { # NAME TITLE
  local geo id
  id=$(x11 "$1" xdotool search --name "$2" | head -n 1) || return 1
  geo=$(x11 "$1" xdotool getwindowgeometry --shell "$id") || return 1
  python3 -I -c 'import sys
d = dict(l.split("=", 1) for l in sys.stdin.read().split() if "=" in l)
print(int(d["X"]) + int(d["WIDTH"]) // 2, int(d["Y"]) + int(d["HEIGHT"]) // 2)' <<<"$geo"
}

patches_match() { # RGB WIDTH NAME
  local rgb=$1 width=$2 name=$3 screen title centre got want ok=0
  screen=$(mktemp "$W/patch-screen.XXXXXX")
  xwd_file "$name" "$screen" >/dev/null || fail "xwd failed on testenv $name"
  for title in salsa-patch-grey salsa-patch-red; do
    centre=$(patch_centre "$name" "$title") || fail "no window $title on testenv $name"
    # shellcheck disable=SC2086  # CX CY
    got=$(python3 -I "$C36/patch.py" "$rgb" "$width" $centre) || return 1
    # shellcheck disable=SC2086
    want=$(python3 -I "$C36/patch.py" "$screen" "$width" $centre) || return 1
    if ! python3 -I -c 'import sys
g = [float(v) for v in sys.argv[1].split()]
w = [float(v) for v in sys.argv[2].split()]
sys.exit(0 if all(abs(a - b) <= 6 for a, b in zip(g, w)) else 1)' "$got" "$want"; then
      echo "$title at $centre: got $got, the X screen $want" >&2
      ok=1
    fi
  done
  return $ok
}

psnr_png() { # PNG NAME
  local rgb screen wh
  rgb=$(mktemp "$W/psnr-png.XXXXXX")
  screen=$(mktemp "$W/psnr-screen.XXXXXX")
  wh=$(png_rgb "$1" "$rgb") || fail "$1 isn't an 8-bit RGB PNG"
  [[ $(xwd_file "$2" "$screen") == "$wh" ]] || fail "$1 ($wh) isn't testenv $2's size"
  psnr "$rgb" "$screen"
}

# The Video profile's server: salsa frame's H.264 decoder. A target's sessions take the Video
# profile, and forced Epochs (off by default), from what its probe stored (gate 35's `ready`).
video_rdp_toml() {
  printf '[rdp]\nh264_decoder = "openh264"\n\n'
}

stable_picture() { # NAME SESSION
  local i a b
  for ((i = 0; i < 30; i++)); do
    a=$(picture "$1" "$2") || a=""
    sleep 0.3
    b=$(picture "$1" "$2") || b=""
    if [[ -n $a && $a == "$b" ]]; then
      echo "$a"
      return 0
    fi
  done
  return 1
}

cleanup36() {
  local p
  for p in "${PATCH_PIDS[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  for p in "${PATCH_PIDS[@]}"; do wait "$p" 2>/dev/null || true; done
  cleanup35
}
