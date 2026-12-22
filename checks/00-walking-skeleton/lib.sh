# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Shared by the check scripts of every gate: start and stop `salsa serve --dev`, and read
# its startup line.
#
#   source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"
#   salsa_start [extra serve args...]  sets SALSA_PID SALSA_URL SALSA_SWP SALSA_STATE SALSA_STARTUP_S;
#                                      it listens on $SALSA_LISTEN (default 127.0.0.1:0). With gate
#                                      01's lib loaded, the test sshd then trusts the new server's
#                                      user CA (sshd_trust). Each call makes a new state
#                                      directory, unless SALSA_KEEP_STATE=1, which restarts on
#                                      $SALSA_STATE as a real restart does (jobs' owners live in
#                                      its salsa.db)
#   held_port [ADDR]                   a port on ADDR (127.0.0.1) held for the next salsa serve on it
#                                      (salsa_start's SALSA_LISTEN, login_start's PORT)
#   salsa_stop                         SIGTERM; fails unless it exits 0 within 2 s
#   mono_ms                            the machine's own clock, in ms: the clock a deadline is
#                                      measured on
#   mono_since T0                      the ms since T0, a mono_ms reading: a deadline's or a limit's
#   stamp                              a reading of both clocks, for a duration measured to the µs
#   ms_since STAMP, us_since STAMP     the ms or µs since STAMP: a duration of the machine's work
#   took_us STAMP                      sets US to us_since's µs, in the caller's shell: for a measure

SALSA_BIN=${SALSA_BIN:-$REPO_ROOT/target/release/salsa}

fail() {
  echo "FAIL: $*" >&2
  exit 1
}

# True while the process exists and isn't a zombie (kill -0 succeeds on zombies). A stat that
# can't be read means gone: bash reaps its finished background jobs while it waits for sed, so a
# zombie can vanish between a check that the file exists and the read.
alive() {
  local state
  state=$(sed -E 's/.*\) (.).*/\1/' "/proc/$1/stat" 2>/dev/null) || return 1
  [[ -n $state && $state != Z ]]
}

# The milliseconds the machine has run, from /proc/uptime: what a check measures a deadline on.
# The wall clock (`date`) doesn't say how long a process has had. The reference machine is a VM that
# its host pauses, for seconds or for minutes. A pause counts on neither this clock nor the clocks
# that the processes' own timers run on (CLOCK_MONOTONIC), and when the VM runs again the wall
# clock is stepped forward over it. A deadline on the wall clock then passes while the process
# it waits for has run for a fraction of the time (seen in 45.rungs.rdp: a probe 30 s into its
# hold "didn't end within 60 s"). checks/scratch/clock.sh holds this for the helpers that
# wait.
mono_ms() {
  _mono
  echo "$MONO"
}
_mono() { # sets MONO to mono_ms's reading, with no process of its own
  local up
  read -r up _ </proc/uptime
  MONO=$((${up%.*} * 1000 + 10#${up#*.} * 10))
}
mono_since() { echo $(($(mono_ms) - $1)); }

# A duration that is reported or held to a limit finer than mono_ms's 10 ms is counted by the
# wall clock, to the µs, unless the two clocks disagree by more than 50 ms: then the wall clock
# was stepped over a pause between the readings, and the machine's clock counts it. The wall
# clock is read next to what is timed (last in stamp, first in took_us), and the machine's with
# no process of its own: so took_us, which a measure calls in its own shell, times what
# a second reading of `date` did.
stamp() {
  _mono
  echo "$(date +%s%N) $MONO" # wall clock: beside the machine's, which overrules it
}
took_us() { # STAMP: sets US
  local w0 m0 w1 m1 dw dm
  w1=$(date +%s%N) # wall clock: beside the machine's, which overrules it
  _mono
  m1=$MONO
  read -r w0 m0 <<<"$1"
  [[ $w0 =~ ^[0-9]+$ && ${m0:-} =~ ^[0-9]+$ ]] || fail "took_us, us_since and ms_since take a reading of stamp, not '$1'"
  dw=$(((w1 - w0) / 1000))
  dm=$(((m1 - m0) * 1000))
  if ((dw - dm > 50000 || dm - dw > 50000)); then US=$dm; else US=$dw; fi
}
us_since() {
  took_us "$1"
  echo "$US"
}
ms_since() {
  took_us "$1"
  echo $((US / 1000))
}

# A free TCP port on 127.0.0.1 for a server started on it later: below the kernel's ephemeral
# range (ip_local_port_range), so that no connection's source port and no bind to port 0 takes it
# first; any free port where there is no such range. It is let go at once: for a program that
# binds it itself and takes no socket, or for a port nothing listens on. salsa serve's port is
# held_port's.
free_port() {
  python3 -I -c '
import random, socket
try:
    low = int(open("/proc/sys/net/ipv4/ip_local_port_range").read().split()[0])
except (OSError, ValueError):
    low = 0
for port in [random.randrange(20000, low) for _ in range(100)] if low > 21000 else []:
    with socket.socket() as t:
        try:
            t.bind(("127.0.0.1", port))
        except OSError:
            continue
    print(port)
    break
else:
    with socket.socket() as t:
        t.bind(("127.0.0.1", 0))
        print(t.getsockname()[1])'
}

# A port for salsa serve, held from the pick until the server takes it (tools/held_port.py): a TCP
# socket bound on ADDR (127.0.0.1 unless given), not yet listening, so a connection to it is
# refused, and a UDP socket on the same port, held by a small process until the next salsa serve
# started on it (salsa_start, login_start) takes both as its listening sockets (LISTEN_FDS), or
# this script exits. A port free_port picked is let go at once, and any bind may take it before
# the server's own; one held can't be taken. `PORT=$(held_port)`.
held_port() { # [ADDR]
  python3 -I "$REPO_ROOT/tools/held_port.py" hold --watch $$ --addr "${1:-127.0.0.1}"
}

# Sets SALSA_EXEC to the command that starts salsa serve on ADDR's port: through tools/held_port.py,
# which hands it the sockets held_port holds for the port, or starts it as it is when nothing
# holds it (a restart on the port it had, a port taken on purpose); nothing for port 0.
salsa_exec() { # ADDR
  SALSA_EXEC=()
  [[ ${1##*:} == 0 ]] || SALSA_EXEC=(python3 -I "$REPO_ROOT/tools/held_port.py" exec --port "${1##*:}" --unheld-ok --)
}

salsa_start() {
  if [[ ${SALSA_KEEP_STATE:-} != 1 || -z ${SALSA_STATE:-} ]]; then
    SALSA_STATE=$(mktemp -d "${GATE_TMP:-/tmp}/salsa-state.XXXXXX")
  fi
  local out="$SALSA_STATE/stdout" err="$SALSA_STATE/stderr" t0 line="" i
  [[ -x $SALSA_BIN ]] || fail "$SALSA_BIN is missing (the build.release check builds it)"
  t0=$(stamp)
  # Created here, so the first poll can't run before the background shell has opened them.
  : >"$out"
  : >"$err"
  salsa_exec "${SALSA_LISTEN:-127.0.0.1:0}"
  "${SALSA_EXEC[@]}" "$SALSA_BIN" serve --dev --listen "${SALSA_LISTEN:-127.0.0.1:0}" --state-dir "$SALSA_STATE" \
    --web-root "$REPO_ROOT/web/dist" "$@" >"$out" 2>"$err" &
  SALSA_PID=$!
  for ((i = 0; i < 1000; i++)); do # up to 10 s
    line=$(jq -cR 'fromjson? | select(.event? == "listening")' "$out" 2>/dev/null | head -n 1)
    [[ -n $line ]] && break
    if ! alive "$SALSA_PID"; then
      echo "salsa serve exited before listening. Its stderr:" >&2
      tail -n 40 "$err" >&2
      SALSA_PID=""
      fail "salsa serve did not start"
    fi
    sleep 0.01
  done
  [[ -n $line ]] || fail "salsa serve printed no startup line within 10 s"
  SALSA_STARTUP_S=$(awk -v us="$(us_since "$t0")" 'BEGIN { printf "%.3f", us / 1e6 }')
  SALSA_URL=$(jq -r .url <<<"$line")
  SALSA_SWP=$(jq -r .swp <<<"$line")
  [[ $SALSA_URL == https://127.0.0.1:* && $SALSA_SWP == wss://127.0.0.1:* ]] ||
    fail "unexpected URLs in the startup line: $line"
  # Sessions log in with certificates from the server's user CA, which the test sshd
  # must trust: gate 01's lib defines sshd_trust, a no-op when no test sshd runs.
  if declare -F sshd_trust >/dev/null; then sshd_trust "$SALSA_STATE"; fi
}

salsa_stop() {
  local pid=${SALSA_PID:-} t0 ms=0 rc
  [[ -n $pid ]] || return 0
  SALSA_PID=""
  t0=$(mono_ms)
  kill -TERM "$pid" 2>/dev/null || return 0
  # Graceful shutdown must finish within 2 s, measured by the machine's clock: a count of sleeps
  # would end early whenever a sleep fails.
  while alive "$pid"; do
    ms=$(mono_since "$t0")
    ((ms < 2000)) || break
    sleep 0.01
  done
  if alive "$pid"; then
    kill -KILL "$pid" 2>/dev/null
    wait "$pid" 2>/dev/null
    echo "salsa serve was still running 2 s after SIGTERM (${ms} ms). The end of its stderr:" >&2
    tail -n 20 "$SALSA_STATE/stderr" >&2
    return 1
  fi
  rc=0
  wait "$pid" || rc=$?
  if ((rc != 0)); then
    echo "salsa serve exited $rc after SIGTERM" >&2
    return 1
  fi
}
