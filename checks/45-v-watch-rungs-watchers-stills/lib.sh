# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 45's helpers, on top of gate 31's (`pw`, `pw_bg`, `pw_done`, `steps`, `ev`, `evs`,
# `viewer_of`, `cue`, `call`, `page`), which bring 30's (`desk_env`, `dj`, `sid_of`), 26's (rdp
# testenvs, `secret_for`), 25's (`dev_stats`, `keep_awake`, `let_sleep`), 24's (vnc testenvs,
# `hold_desktop`, `desktop`, `probe_done`, `x11`, `secret`), 09's and 05's (`api`, `expect`,
# `wait_for`):
#
#   C45                             this directory
#   video_on NAME / video_off       gate 34's: ffplay's testsrc2 (640x360, 30 fps) on testenv NAME's
#                                   display, until video_off (copied: gate 34's lib sources a
#                                   second chain of the same libs)
#   jq_at FILE FILTER               true when jq FILTER holds on FILE
#   budget_toml DESKTOPS UNITS      a [budget] table
#   v_env TOML                      salsa serve --dev with TOML as its config (gate 30's desk_env)
#   rungs_at NAME SID               the session's dev stats into $W/NAME.json (fails unless 200)
#   rung SID RUNG FILTER            true when jq FILTER holds on the dev stats' .video.rungs[RUNG]
#   budget_at NAME                  GET /api/dev/budget into $W/NAME.json; fails unless 200
#   frames_of NAME                  probe watch NAME's VideoFrame events, as one JSON array
#   opener NAME TARGET MS [ARGS...] hold_desktop over V: an opener for MS ms (sets NAME_SID)
#   watcher NAME SID SCRIPT [ARGS...]   probe watch NAME in the background (pw_bg), joining SID
#   cleanup45                       the EXIT trap: the videos, then gate 31's cleanup
source "$REPO_ROOT/checks/31-watch-and-take-over-live/lib.sh"

C45="$REPO_ROOT/checks/45-v-watch-rungs-watchers-stills"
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
  done
  VIDEO_ENVS=()
}

jq_at() { # FILE FILTER
  jq -e "$2" "$1" >/dev/null 2>&1
}

budget_toml() { # DESKTOPS UNITS
  printf '[budget]\ndesktops = %s\nencode_units = %s\n\n' "$1" "$2"
}

v_env() { # TOML
  desk_env "$1"
}

rungs_at() { # NAME SID
  dev_stats "$2" "$W/$1.json"
}

rung() { # SID RUNG FILTER
  dev_stats "$1" "$W/rung.json"
  jq -e --arg r "$2" ".video.rungs[\$r] | $3" "$W/rung.json" >/dev/null 2>&1
}

budget_at() { # NAME
  local code
  code=$(curl -sS -k -o "$W/$1.json" -w '%{http_code}' "$SALSA_URL/api/dev/budget") ||
    fail "curl GET /api/dev/budget failed"
  [[ $code == 200 ]] || fail "GET /api/dev/budget: HTTP $code: $(head -c 300 "$W/$1.json")"
}

frames_of() { # NAME
  jq -cs '[.[] | select(.type == "VideoFrame")]' "$W/$1/events.jsonl"
}

opener() { # NAME TARGET MS [ARGS...]
  local name=$1 target=$2 ms=$3
  shift 3
  hold_desktop "$name" "$target" "$ms" --egress v "$@"
}

watcher() { # NAME SID SCRIPT [ARGS...]
  local name=$1 sid=$2 script=$3
  shift 3
  pw_bg "$name" "$sid" "$script" "$@"
  viewer_of "$name" >/dev/null
}

cleanup45() {
  local p
  for p in "${VIDEO_PIDS[@]}"; do kill "$p" 2>/dev/null || true; done
  cleanup31
}
