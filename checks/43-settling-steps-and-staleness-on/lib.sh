# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 43's helpers, on top of gate 30's (`fake_toml`, `desk_env`, `desk`), which bring 29's, 26's
# (rdp testenvs, `rdp_toml`, `secret`), 25's (`keep_awake`, `dev_stats`), 24's (`x11`), 09's and
# 05's (`serve_env`, `wait_for`):
#
#   C43                            this directory
#   scene_start NAME [--size WxH]  starts scenes.py (1024x768 by default); sets NAME_PORT,
#                                  NAME_LOG (its log), NAME_FIFO (its control FIFO) and NAME_PID.
#                                  Its target is `fake_toml NAME PORT` (vnc, security None)
#   a43 ARGS...                    python3 -I agent43.py --state $SALSA_STATE ARGS…
#   scenario43 NAME ARGS...        a43 scenario NAME ARGS…: prints its ok lines; fails with its FAIL
#   cleanup43                      the EXIT trap: the scene desktops, then gate 30's cleanup
source "$REPO_ROOT/checks/30-agent-desktops-observe-and-act/lib.sh"

C43="$REPO_ROOT/checks/43-settling-steps-and-staleness-on"
SCENES=()

scene_start() { # NAME [--size WxH]
  local name=$1 i pid
  shift
  : >"$W/$name.log"
  rm -f "$W/$name.fifo" "$W/$name.port"
  python3 -I "$C43/scenes.py" "$W/$name.port" "$W/$name.log" "$W/$name.fifo" "$@" 2>"$W/$name.scenes.err" &
  pid=$!
  SCENES+=("$pid")
  for ((i = 0; i < 1500; i++)); do # up to 15 s
    [[ -s $W/$name.port ]] && break
    alive "$pid" || fail "the scene desktop exited early: $(tail -c 400 "$W/$name.scenes.err")"
    sleep 0.01
  done
  [[ -s $W/$name.port ]] || fail "the scene desktop wrote no port within 15 s"
  printf -v "${name}_PORT" '%s' "$(cat "$W/$name.port")"
  printf -v "${name}_LOG" '%s' "$W/$name.log"
  printf -v "${name}_FIFO" '%s' "$W/$name.fifo"
  printf -v "${name}_PID" '%s' "$pid"
}

a43() { python3 -I "$C43/agent43.py" --state "${SALSA_STATE:?}" "$@"; }

scenario43() { # NAME ARGS...
  local name=$1
  shift
  a43 scenario "$name" "$@" 2>"$W/scenario43-$name.err" ||
    fail "the $name scenario: $(tail -c 2500 "$W/scenario43-$name.err")"
}

cleanup43() {
  local p
  for p in "${SCENES[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  for p in "${SCENES[@]}"; do wait "$p" 2>/dev/null || true; done
  cleanup30
}
