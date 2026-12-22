# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 34's helpers, on top of gate 33's (`pt_hold`, `pt_desktop`, `stats_at`, `composite_of`,
# `no_display`, `rdp_lean_toml`), which sit on gates 27's to 00's (`rdp_start`, `rdp_toml`,
# `salsa_start`, `secret`, `hold_desktop`, `probe_done`, `x11`, `xwd_rgb`, `still`, `dev_stats`,
# `display_of`, `keep_awake`, `wait_for`, `alive`, `gone_within`, `adapters_are`, `fail`):
#
#   video_on NAME                    plays ffplay's testsrc2 (640x360, 30 fps) on testenv NAME's
#                                    display, in the background, until video_off
#   video_off                        stops every video_on player, gives the testenv's xterm the input
#                                    focus back (X has no window manager here, and drops the focus
#                                    with ffplay's window), and waits for the screen to still (on
#                                    the testenvs named in VIDEO_ENVS)
#   jq_at FILE FILTER                true when jq FILTER holds on FILE (a stats or probe JSON)
#   sent_of FILE                     .video.primary.sent of a stats file (0 when null)
#   frames_of FILE                   .gfx.frames of a stats file
#   closed_with SESSION REASON       the audit log has session.closed for SESSION with REASON
#   screen_is NAME PROBE             probe PROBE's composite equals testenv NAME's X screen, once
#                                    the screen is still
#   cleanup34                        the EXIT trap: video_off, then gate 33's
source "$REPO_ROOT/checks/33-gfx-passthrough-wasm-codecs-and/lib.sh"
C34="$REPO_ROOT/checks/34-gfx-acks-resume-and-the"
VIDEO_PIDS=()
VIDEO_ENVS=()

video_on() { # NAME
  local display_var="${1}_DISPLAY"
  env -u WAYLAND_DISPLAY -u XDG_SESSION_TYPE -u XAUTHORITY DISPLAY="${!display_var}" SDL_VIDEODRIVER=x11 \
    ffplay -loglevel quiet -f lavfi -i testsrc2=size=640x360:rate=30 -left 200 -top 150 \
    >/dev/null 2>&1 </dev/null &
  VIDEO_PIDS+=("$!")
  VIDEO_ENVS+=("$1")
  sleep 1
  alive "$!" || fail "ffplay didn't start on testenv $1"
}

video_off() {
  local p n
  for p in "${VIDEO_PIDS[@]}"; do kill "$p" 2>/dev/null || true; done
  for p in "${VIDEO_PIDS[@]}"; do wait "$p" 2>/dev/null || true; done
  VIDEO_PIDS=()
  for n in "${VIDEO_ENVS[@]}"; do
    x11 "$n" xdotool search --class XTerm windowfocus --sync >/dev/null 2>&1 ||
      fail "testenv $n's xterm didn't take the focus back"
    wait_for 10 still "$n" || fail "testenv $n's screen didn't still after the video stopped"
  done
  VIDEO_ENVS=()
}

jq_at() { # FILE FILTER
  jq -e "$2" "$1" >/dev/null 2>&1
}

sent_of() { jq -r '.video.primary.sent // 0' "$1"; }
frames_of() { jq -r '.gfx.frames // 0' "$1"; }

closed_with() { # SESSION REASON
  "$SALSA_BIN" audit list --json --limit 0 --state-dir "$SALSA_STATE" </dev/null >"$W/audit.json" 2>"$W/audit.err" &&
    jq -e --arg s "$1" --arg r "$2" '[.entries[] | select(.action == "session.closed" and .subject == $s
      and .detail.reason == $r)] | length == 1' "$W/audit.json" >/dev/null
}

screen_is() { # NAME PROBE
  local want got
  wait_for 10 still "$1" || fail "testenv $1's screen isn't still"
  want=$(xwd_rgb "$1") || fail "xwd failed on testenv $1"
  got=$(composite_of "$2") || fail "probe $2 has no composite: $(head -c 600 "$W/$2.json")"
  [[ $got == "$want" ]] || fail "probe $2's composite ($got) isn't testenv $1's X screen ($want)"
}

cleanup34() {
  local p
  for p in "${VIDEO_PIDS[@]}"; do kill "$p" 2>/dev/null || true; done
  cleanup33
}
