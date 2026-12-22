# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 46's helpers, on top of gate 45's (`video_on`, `video_off`, `jq_at`, `rung`, `cleanup45`),
# which bring 31's (`watch_env`, `pw`, `pw_bg`, `pw_done`, `steps`, `ev`, `evs`, `viewer_of`, `cue`,
# `call`, `lease`, `sessions`, `lease_entries`, `fake_since`, `lines`, `page`), 30's (`fake_start`,
# `fake_toml`, `desk_env`, `dj`, `sid_of`), 29's (`audit_entries`), 25's (`dev_stats`,
# `keep_awake`, `let_sleep`), 24's (`vnc_start`, `x11`), 09's (`log_has`) and 05's (`wait_for`,
# `expect`):
#
#   C46                                this directory
#   apps NAME ARGS...                  python3 -I apps.py --state $SALSA_STATE ARGS…: stdout in
#                                      $W/NAME.json, stderr in $W/NAME.err; fails unless it exits 0
#   live NAME HANDLE SCRIPT [ARGS...]  `salsa-dev probe watch --live` as --dev's agent in the
#                                      foreground: out dir $W/NAME, stdout $W/NAME.out, stderr
#                                      $W/NAME.err, status in RC
#   live_bg NAME HANDLE SCRIPT [ARGS...]  the same in the background; sets NAME_PROBE, for pw_done
#   at_ms NAME TYPE [JQ-SELECT]        the at_ms of probe NAME's first event of TYPE (that also
#                                      matches JQ-SELECT, a jq boolean on the event), or empty
#   pictures_between NAME FROM TO      how many of probe NAME's picture messages (VideoConfig,
#                                      VideoFrame, Still, CursorShape, CursorPosition) have at_ms in
#                                      (FROM, TO)
#   reason_of NAME                     the probe's stderr and its events, for a failure's message
source "$REPO_ROOT/checks/45-v-watch-rungs-watchers-stills/lib.sh"

C46="$REPO_ROOT/checks/46-lite-viewer-mcp-apps-embed"

apps() { # NAME ARGS...
  local name=$1
  shift
  python3 -I "$C46/apps.py" --state "${SALSA_STATE:?}" "$@" >"$W/$name.json" 2>"$W/$name.err" ||
    fail "apps.py $* exited $?: $(tail -c 800 "$W/$name.err")"
}

live() { # NAME HANDLE SCRIPT [ARGS...]
  local name=$1 handle=$2 script=$3
  shift 3
  rm -rf "${W:?}/$name"
  RC=0
  "$DEV" probe watch --live --agent-file "$SALSA_STATE/dev-agent.json" --insecure --join "$handle" \
    --script "$script" --out "$W/$name" "$@" >"$W/$name.out" 2>"$W/$name.err" || RC=$?
}

live_bg() { # NAME HANDLE SCRIPT [ARGS...]
  local name=$1 handle=$2 script=$3 pid
  shift 3
  rm -rf "${W:?}/$name"
  "$DEV" probe watch --live --agent-file "$SALSA_STATE/dev-agent.json" --insecure --join "$handle" \
    --script "$script" --out "$W/$name" "$@" >"$W/$name.out" 2>"$W/$name.err" &
  pid=$!
  PROBES31+=("$pid")
  printf -v "${name}_PROBE" '%s' "$pid"
}

at_ms() { # NAME TYPE [JQ-SELECT]
  jq -rs --arg t "$2" "[.[] | select(.type == \$t) | select(${3:-true})][0].at_ms // empty" \
    "$W/$1/events.jsonl" 2>/dev/null
}

pictures_between() { # NAME FROM TO
  jq -s --argjson a "$2" --argjson b "$3" '[.[] | select(.type | IN("VideoConfig", "VideoFrame", "Still",
    "CursorShape", "CursorPosition")) | select(.at_ms > $a and .at_ms < $b)] | length' "$W/$1/events.jsonl"
}

reason_of() { # NAME
  printf '%s | %s' "$(tail -c 500 "$W/$1.err" 2>/dev/null)" "$(evs "$1")"
}
