# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 48's helpers, on top of gate 47's, which bring 31's (`page`, `lease`, `sessions`), 30's
# (`fake_start`, `fake_toml`, `desk_env`, `dj`), 25's (`keep_awake`, `let_sleep`), 09's (`log_has`),
# 05's (`api`, `expect`, `cli`, `auth_headers`, `wait_for`, `free_port`, `target_toml`,
# `serve_env`), 01's (`sshd_start`) and 47's own (`wsproxy_start`, `websockify_start`,
# `sandboxes_toml`, `ws_env`, `vault`, `rows`):
#
#   C48, TX                         this directory, and its transcripts/
#   vendor_start NAME TRANSCRIPT [ARGS...]   vendor.py serve TRANSCRIPT; sets NAME_PORT,
#                                   NAME_LOG (one JSON line per request) and NAME_PID
#   example NAME SCRIPT ARGS...     runs sdk/python/examples/SCRIPT --agent-file $AGENT_FILE --json
#                                   ARGS… (at most 120 s): stdout in $W/NAME.out, stderr in
#                                   $W/NAME.err, its status in RC
#   example_bg NAME SCRIPT ARGS...  the same in the background; sets NAME_PID (wait with
#                                   example_wait NAME)
#   example_wait NAME               waits for a background example (at most 120 s); sets RC
#   out_line NAME JQ [SECONDS]      waits (default 30 s) for a line of $W/NAME.out that JQ (a
#                                   jq -e filter over one line) accepts, and prints it
#   events_mark NAME                how many lines fake desktop NAME's input log has now
#   loops_py ARGS...                python3 -I loops.py ARGS…
#   cleanup48                       the EXIT trap: the fake vendors and examples, then gate 47's
source "$REPO_ROOT/checks/47-ephemeral-targets-rfb-ssh-over/lib.sh"

C48="$REPO_ROOT/checks/48-vendor-computer-use-adapters-and"
TX="$C48/transcripts"
EXAMPLES="$REPO_ROOT/sdk/python/examples"
# The SDK from the repository: the examples and the measure import salsa_sdk from here.
export PYTHONPATH="$REPO_ROOT/sdk/python/src"
VENDOR_PIDS=()
EXAMPLE_PIDS=()

vendor_start() { # NAME TRANSCRIPT [ARGS...]
  local name=$1 transcript=$2 pid i
  shift 2
  rm -f "$W/$name.vport"
  python3 -I "$C48/vendor.py" serve "$transcript" --port-file "$W/$name.vport" --log "$W/$name.vlog" "$@" \
    2>"$W/$name.vendor.err" &
  pid=$!
  VENDOR_PIDS+=("$pid")
  for ((i = 0; i < 1000; i++)); do
    [[ -s $W/$name.vport ]] && break
    alive "$pid" || fail "the fake vendor $name exited early: $(tail -c 400 "$W/$name.vendor.err")"
    sleep 0.01
  done
  [[ -s $W/$name.vport ]] || fail "the fake vendor $name wrote no port within 10 s"
  printf -v "${name}_PORT" '%s' "$(cat "$W/$name.vport")"
  printf -v "${name}_LOG" '%s' "$W/$name.vlog"
  printf -v "${name}_PID" '%s' "$pid"
}

example() { # NAME SCRIPT ARGS...
  local name=$1 script=$2
  shift 2
  RC=0
  timeout 120 python3 "$EXAMPLES/$script" --agent-file "$AGENT_FILE" --json "$@" \
    >"$W/$name.out" 2>"$W/$name.err" || RC=$?
}

example_bg() { # NAME SCRIPT ARGS...
  local name=$1 script=$2
  shift 2
  : >"$W/$name.out"
  timeout 120 python3 "$EXAMPLES/$script" --agent-file "$AGENT_FILE" --json "$@" \
    >"$W/$name.out" 2>"$W/$name.err" &
  EXAMPLE_PIDS+=("$!")
  printf -v "${name}_PID" '%s' "$!"
}

example_wait() { # NAME
  local pid_var="${1}_PID"
  RC=0
  wait "${!pid_var}" || RC=$?
}

out_line() { # NAME JQ [SECONDS]
  local name=$1 filter=$2 secs=${3:-30} i line
  for ((i = 0; i < secs * 10; i++)); do
    while IFS= read -r line; do
      if jq -e "$filter" >/dev/null 2>&1 <<<"$line"; then
        printf '%s\n' "$line"
        return 0
      fi
    done <"$W/$name.out"
    sleep 0.1
  done
  fail "no line of the example $name's output matches $filter within $secs s; stdout: $(tail -c 600 "$W/$name.out"); stderr: $(tail -c 600 "$W/$name.err")"
}

events_mark() { # NAME
  local var="${1}_EVENTS"
  wc -l <"${!var}" | tr -d ' '
}

loops_py() { python3 -I "$C48/loops.py" "$@"; }

cleanup48() {
  local p
  for p in "${EXAMPLE_PIDS[@]}" "${VENDOR_PIDS[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  for p in "${EXAMPLE_PIDS[@]}" "${VENDOR_PIDS[@]}"; do wait "$p" 2>/dev/null || true; done
  cleanup47
}
