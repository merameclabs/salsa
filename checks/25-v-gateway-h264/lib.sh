# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 25 helpers, on top of gate 23's (the sandbox probe, cgroups) and gate 24's (testenvs,
# desktop probes), which both sit on gate 09's:
#
#   display_of ROLE SESSION         the pid of salsa serve's child `salsa ROLE --session SESSION`
#                                   (ROLE frame or encode); fails when there is none
#   display_pids NAME               after hold_desktop NAME: sets NAME_FRAME and NAME_ENCODE, waiting
#                                   up to 5 s for both
#   dev_stats SESSION [FILE]        GET /api/dev/sessions/SESSION/stats into FILE (default
#                                   $W/stats.json); fails unless it is 200
#   video_toml NAME PORT            vnc_toml without a password: a [[target]] of kind vnc
#   sandboxed PID WHAT              the /proc checks gate 24 makes of an adapter: Seccomp 2 with
#                                   at least 2 filters, NoNewPrivs, no capabilities, not dumpable,
#                                   no core dumps, a network namespace with only lo
#   keep_awake                      starts tools/keep-awake (an idle-class busy loop on each
#                                   CPU) and waits for its loops: no CPU goes idle until
#                                   let_sleep, or until the script ends. For a window that
#                                   measures the CPU time of processes that wake many times a
#                                   second (tools/keep-awake says why: the host slows a vCPU that just woke)
#   let_sleep                       stops it
#   cleanup25                       the EXIT trap: let_sleep, gate 24's cleanup, then a delegated
#                                   cgroup
source "$REPO_ROOT/checks/23-compartments-hardening/lib.sh"
source "$REPO_ROOT/checks/24-vnc-desktop/lib.sh"

display_of() { # ROLE SESSION
  local p
  for p in $(children "$SALSA_PID"); do
    if [[ $(role "$p") == "$1" && $(session_of "$p") == "$2" ]]; then
      echo "$p"
      return 0
    fi
  done
  return 1
}

display_pids() { # NAME
  local sid_var="${1}_SID" i f="" e=""
  for ((i = 0; i < 500; i++)); do # up to 5 s
    f=$(display_of frame "${!sid_var}") || f=""
    e=$(display_of encode "${!sid_var}") || e=""
    [[ -n $f && -n $e ]] && break
    sleep 0.01
  done
  [[ -n $f ]] || fail "desktop session ${!sid_var} has no 'salsa frame' child of salsa serve"
  [[ -n $e ]] || fail "desktop session ${!sid_var} has no 'salsa encode' child of salsa serve"
  printf -v "${1}_FRAME" '%s' "$f"
  printf -v "${1}_ENCODE" '%s' "$e"
}

dev_stats() { # SESSION [FILE]
  local out=${2:-$W/stats.json} code
  code=$(curl -sS -k -o "$out" -w '%{http_code}' "$SALSA_URL/api/dev/sessions/$1/stats") ||
    fail "curl GET /api/dev/sessions/$1/stats failed"
  [[ $code == 200 ]] || fail "GET /api/dev/sessions/$1/stats: HTTP $code: $(head -c 300 "$out")"
}

video_toml() { vnc_toml "$1" "$2"; } # NAME PORT

sandboxed() { # PID WHAT
  local p=$1 what=$2 v c core ifs
  v=$(status_of "$p" Seccomp)
  [[ $v == 2 ]] || fail "$what: Seccomp is '$v', want 2 (filter mode)"
  v=$(status_of "$p" Seccomp_filters)
  if ! [[ $v =~ ^[0-9]+$ ]] || ((v < 2)); then fail "$what: Seccomp_filters is '$v', want at least 2"; fi
  v=$(status_of "$p" NoNewPrivs)
  [[ $v == 1 ]] || fail "$what: NoNewPrivs is '$v', want 1"
  for c in CapPrm CapEff CapBnd CapAmb; do
    v=$(status_of "$p" "$c")
    [[ $v == 0000000000000000 ]] || fail "$what: $c is '$v', want no capabilities"
  done
  [[ $(stat -c %u "/proc/$p/status") != "$(id -u)" ]] || fail "$what: /proc/$p/status is ours, so it is dumpable"
  core=$(awk '/^Max core file size/ { print $5, $6 }' "/proc/$p/limits")
  [[ $core == "0 0" ]] || fail "$what: the core file size limit is '$core', want '0 0'"
  ifs=$(awk -F: 'NR > 2 { gsub(/ /, "", $1); print $1 }' "/proc/$p/net/dev" | paste -sd, -)
  [[ $ifs == lo ]] || fail "$what: its network namespace has the interfaces '$ifs', want only lo"
}

AWAKE=""
awake_ready() { [[ $(head -n 1 "$W/awake.out" 2>/dev/null) == "awake "* ]]; }
keep_awake() {
  python3 "$REPO_ROOT/tools/keep-awake" 300 >"$W/awake.out" 2>&1 &
  AWAKE=$!
  wait_for 10 awake_ready || fail "tools/keep-awake didn't start its loops: $(head -c 300 "$W/awake.out")"
}
let_sleep() {
  [[ -z $AWAKE ]] || kill -TERM "$AWAKE" 2>/dev/null || true
  AWAKE=""
}

cleanup25() {
  let_sleep
  cleanup24
  remove_cgroup
}
