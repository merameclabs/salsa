# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 24 helpers, on top of gate 09's (salsa serve, the process tree, the dev probe, the log)
# and gate 05's (the agent API through curl, the CLI, wait_for):
#
#   x11 NAME CMD...                 runs an X client on testenv NAME's display, without the Wayland
#                                   variables (x11vnc refuses them) or XAUTHORITY
#   vnc_start NAME [ARGS...]        starts `salsa-dev testenv vnc --json ARGS` (--password-file F,
#                                   --size WxH); sets NAME_PORT NAME_DISPLAY NAME_DIR NAME_PID
#                                   (the testenv's pid) and NAME_OUT (its JSON's file)
#   vnc_stop NAME                   SIGTERM to the testenv; true if it exits within 10 s
#   vnc_toml NAME PORT [PASSWORD_REF]   a [[target]] table of kind vnc on 127.0.0.1:PORT
#   secret NAME TARGET VALUE        puts VALUE in $SALSA_STATE's vault as NAME, bound to TARGET; the
#                                   value goes on stdin, through printf, never as an argument
#   desktop NAME TARGET [ARGS...]   runs `salsa-dev probe desktop` on $SALSA_SWP in the foreground:
#                                   its JSON in $W/NAME.json, stderr in $W/NAME.err, status in RC
#   hold_desktop NAME TARGET MS [ARGS...]   the same in the background, with --hold-ms MS and a
#                                   session file: sets NAME_SID, NAME_PID (its adapter) and
#                                   NAME_PROBE (the probe's pid); its JSON is $W/NAME.json
#   probe_done NAME SECONDS         true once the background probe NAME has exited, within SECONDS
#                                   of the machine's own clock (mono_ms)
#   cleanup24                       the EXIT trap: the probes, the testenvs, salsa serve, the sshd.
#                                   First it names each testenv that had exited before it, with the
#                                   end of its stderr (`stopped by SIGTERM at unix time T`, when a
#                                   signal from outside the check stopped it)
source "$REPO_ROOT/checks/09-compartments/lib.sh"

VNC_ENVS=()
VNC_ENV_NAMES=() # NAME|ERR_FILE for each of VNC_ENVS
VNC_STOPPED=()   # the testenvs vnc_stop stopped
PROBES=()

x11() { # NAME CMD...
  local display_var="${1}_DISPLAY"
  shift
  env -u WAYLAND_DISPLAY -u XDG_SESSION_TYPE -u XAUTHORITY DISPLAY="${!display_var}" "$@"
}

vnc_start() { # NAME [ARGS...]
  local name=$1 out i pid
  shift
  out=$(mktemp "$W/vnc-$name.XXXXXX")
  "$DEV" testenv vnc --json "$@" >"$out" 2>"$out.err" &
  pid=$!
  VNC_ENVS+=("$pid")
  VNC_ENV_NAMES+=("$name|$out.err")
  for ((i = 0; i < 1500; i++)); do # up to 15 s: Xvfb, the xterm and x11vnc start one by one
    jq -e .port "$out" >/dev/null 2>&1 && break
    if ! alive "$pid"; then
      tail -n 20 "$out.err" >&2
      fail "salsa-dev testenv vnc $* exited early"
    fi
    sleep 0.01
  done
  jq -e .port "$out" >/dev/null 2>&1 || fail "salsa-dev testenv vnc printed no JSON within 15 s"
  printf -v "${name}_PORT" '%s' "$(jq -r .port "$out")"
  printf -v "${name}_DISPLAY" '%s' "$(jq -r .display "$out")"
  printf -v "${name}_DIR" '%s' "$(jq -r .dir "$out")"
  printf -v "${name}_PID" '%s' "$pid"
  printf -v "${name}_OUT" '%s' "$out"
}

vnc_stop() { # NAME
  local pid_var="${1}_PID" pid t0
  pid=${!pid_var}
  VNC_STOPPED+=("$pid")
  kill -TERM "$pid" 2>/dev/null || return 0
  t0=$(mono_ms)
  while alive "$pid"; do
    (($(mono_since "$t0") < 10000)) || return 1
    sleep 0.02
  done
  wait "$pid" 2>/dev/null || true
}

vnc_toml() { # NAME PORT [PASSWORD_REF]
  printf '[[target]]\nname = "%s"\nkind = "vnc"\nhost = "127.0.0.1"\nport = %s\n' "$1" "$2"
  if [[ -n ${3:-} ]]; then printf 'password_ref = "%s"\n' "$3"; fi
  printf '\n'
}

secret() { # NAME TARGET VALUE
  printf '%s' "$3" | "$SALSA_BIN" secret set "$1" --target "$2" --replace --state-dir "$SALSA_STATE" \
    >/dev/null 2>"$W/secret-$1.err" || fail "salsa secret set $1: $(cat "$W/secret-$1.err")"
}

desktop() { # NAME TARGET [ARGS...]
  local name=$1 target=$2
  shift 2
  RC=0
  "$DEV" probe desktop --url "$SALSA_SWP" --insecure --target "$target" "$@" \
    >"$W/$name.json" 2>"$W/$name.err" </dev/null || RC=$?
}

hold_desktop() { # NAME TARGET MS [ARGS...]
  local name=$1 target=$2 ms=$3 i sid="" pid=""
  shift 3
  "$DEV" probe desktop --url "$SALSA_SWP" --insecure --target "$target" --hold-ms "$ms" \
    --session-file "$W/$name.session" "$@" >"$W/$name.json" 2>"$W/$name.err" </dev/null &
  printf -v "${name}_PROBE" '%s' "$!"
  PROBES+=("$!")
  for ((i = 0; i < 1500; i++)); do # up to 15 s
    sid=$(jq -er .session_id "$W/$name.session" 2>/dev/null) && break
    sid=""
    sleep 0.01
  done
  [[ -n $sid ]] || fail "desktop session $name on $target didn't open: $(tail -c 600 "$W/$name.err")"
  printf -v "${name}_SID" '%s' "$sid"
  for ((i = 0; i < 500; i++)); do # its adapter, up to 5 s
    pid=$(adapter_of "$sid") && break
    pid=""
    sleep 0.01
  done
  [[ -n $pid ]] || fail "desktop session $sid has no adapter child of salsa serve"
  printf -v "${name}_PID" '%s' "$pid"
}

# The seconds are the machine's (gate 00's mono_ms), as the probe's own hold is: a step of the
# wall clock doesn't end the wait while the probe still has time.
probe_done() { # NAME SECONDS
  local probe_var="${1}_PROBE" t0
  t0=$(mono_ms)
  while alive "${!probe_var}"; do
    (($(mono_ms) - t0 < $2 * 1000)) || return 1
    sleep 0.05
  done
  wait "${!probe_var}" 2>/dev/null || true
}

# A testenv that exited before the cleanup, and that vnc_stop didn't stop, failed or was stopped
# from outside the check: by another check run's `pkill -f "salsa-dev testenv vnc"` on a shared
# machine, say, and the open then fails with no word of why.
testenvs_gone() {
  local i pid name err
  for i in "${!VNC_ENVS[@]}"; do
    pid=${VNC_ENVS[$i]}
    alive "$pid" && continue
    [[ " ${VNC_STOPPED[*]} " == *" $pid "* ]] && continue
    name=${VNC_ENV_NAMES[$i]%%|*}
    err=${VNC_ENV_NAMES[$i]#*|}
    echo "testenv $name (pid $pid) had exited before the cleanup: $(tail -c 400 "$err" 2>/dev/null)" >&2
  done
}

cleanup24() {
  local p
  testenvs_gone
  for p in "${PROBES[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  for p in "${VNC_ENVS[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  for p in "${VNC_ENVS[@]}"; do wait "$p" 2>/dev/null || true; done
  jobs_cleanup
}
