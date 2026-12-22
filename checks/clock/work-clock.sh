# shellcheck shell=bash
# A clock of the machine's work, which a stop of the whole VM doesn't move, for a check's deadline.
# Source it after gate 00's lib (its `_mono`).
#
# The reference machine's host stops the whole VM, often for about 15 s, and the machine's own clock
# (gate 00's mono_ms, /proc/uptime) counts such a stop as the wall clock does: tools/vm-pauses
# records them as "paused 14.5 s (real clock 14.5 s)". No process ran in it, the product's no more
# than the check's, yet a deadline of 15 s on mono_ms passed in one (app.live.thumbs on 2026-11-30:
# "three different stills didn't come within 15 s", one read of a thumbnail, which the server
# answers within 3 s, 15 s long, and nothing in the server's log).
#
# So a ticker in the background reads the machine's clock every 0.1 s, and a tick over a second
# late means that nothing ran: that time is a pause, which work_ms leaves out, as salsa-dev's
# `Deadline` (desktop.rs), the adapter's VNC handshake and the page's liveness count a pause as no
# one's silence. A reading taken before the ticker has woken from a pause counts it too.
#
# A second is the grain for a deadline of many seconds. A limit of a second or two wants a finer one
# (work_clock's LATE_MS): the machine also stands still for less, and in pieces. On 2026-12-06 it
# did from 10:17:48.8 to 10:17:51.6, of which tools/vm-pauses, with its grain of 2 s, saw 2.0 s:
# 22.kill.edge's kill, 1.06 to 1.44 s in 86 runs, took 3.98 s against its 2 s, and a pair of 2 s
# jobs of 20.runs.handles 4.75 s. A busy machine alone doesn't make a tick late: with 28 processes
# spinning on the 7 cores (a load of 18 and rising) the latest of 298 ticks came 10 ms late, so 200
# ms late is a machine that stood still, not one that is busy.
#
#   work_clock DIR [LATE_MS]   starts the ticker (WORK_CLOCK_PID), which writes DIR/work-clock and
#                     ends with this shell. A tick LATE_MS (1000) or more late is a pause
#   work_ms           the machine's ms less the pauses so far: a deadline's clock
#   work_since T0     the ms since T0, a work_ms reading
#   work_paused       the ms of pauses so far, for a message
#   work_wait S CMD…  gate 05's wait_for, its S seconds on the work clock

WORK_CLOCK=""
WORK_CLOCK_PID=""
WORK_CLOCK_GAP=1100 # two ticks further apart than this, in ms, have a pause between them

work_clock() { # DIR [LATE_MS]
  local fifo=$1/work-clock.fifo
  [[ ${2:-1000} =~ ^[1-9][0-9]*$ ]] || fail "work_clock: LATE_MS is a number of ms, not '$2'"
  WORK_CLOCK=$1/work-clock
  WORK_CLOCK_GAP=$((${2:-1000} + 100))
  _mono
  printf '0 %s\n' "$MONO" >"$WORK_CLOCK"
  mkfifo "$fifo"
  (
    local parent=$$ paused=0 last=$MONO gap fd
    # read -t waits on a FIFO that nothing writes to: a sleep with no process of its own.
    exec {fd}<>"$fifo"
    while kill -0 "$parent" 2>/dev/null; do
      read -r -t 0.1 -u "$fd" _ || :
      _mono
      gap=$((MONO - last))
      ((gap > WORK_CLOCK_GAP)) && paused=$((paused + gap - 100))
      last=$MONO
      printf '%s %s\n' "$paused" "$last" >"$WORK_CLOCK"
    done
  ) </dev/null >/dev/null 2>&1 &
  WORK_CLOCK_PID=$!
}

work_paused() {
  local p="" l="" i
  [[ -n $WORK_CLOCK ]] || fail "work_ms before work_clock"
  # The ticker rewrites the file in place: a read between its truncation and its write is empty.
  for ((i = 0; i < 100; i++)); do
    read -r p l <"$WORK_CLOCK" 2>/dev/null && [[ $p =~ ^[0-9]+$ && $l =~ ^[0-9]+$ ]] && break
  done
  [[ $p =~ ^[0-9]+$ && $l =~ ^[0-9]+$ ]] || fail "the work clock's ticker wrote '$p $l'"
  _mono
  # The ticker hasn't ticked since a pause yet: count it as the ticker will.
  if ((MONO - l > WORK_CLOCK_GAP)); then p=$((p + MONO - l - 100)); fi
  echo "$p"
}

work_ms() {
  local p
  p=$(work_paused)
  _mono
  echo $((MONO - p))
}

work_since() { echo $(($(work_ms) - $1)); }

work_wait() { # SECONDS CMD...: gate 05's wait_for, on the work clock
  local t0 limit=$(($1 * 1000))
  shift
  t0=$(work_ms)
  until "$@"; do
    (($(work_since "$t0") <= limit)) || return 1
    sleep 0.1
  done
}
