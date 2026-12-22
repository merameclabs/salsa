#!/usr/bin/env bash
# wait_for (gate 05) and probe_done (gate 24) keep their deadlines on the machine's clock, and
# ms_since and us_since (gate 00) count a duration of it, while the wall clock steps forwards and
# backwards (clock-lib.sh says how, and why). checks/clock/stops.sh holds the other helpers.
set -euo pipefail
source "$REPO_ROOT/checks/24-vnc-desktop/lib.sh"
source "$REPO_ROOT/checks/scratch/clock-lib.sh"

for step in 1000 -1000; do
  # wait_for goes on to what comes at its third try, well within its seconds.
  stepping "$step"
  POLLS=0
  wait_for 60 third || fail "wait_for 60 gave up at try $POLLS while the wall clock stepped by $step s"
  unread "wait_for"
  # And it gives up on what never comes, after its seconds of the machine's clock.
  t0=$(mono_ms)
  if wait_for 1 never; then fail "wait_for 1 of what never comes was true"; fi
  ms=$(($(mono_ms) - t0))
  ((ms >= 1000)) || fail "wait_for 1 gave up after $ms ms of the machine's clock (the wall clock stepped by $step s)"
  unread "wait_for"

  # probe_done waits for a process that ends after its first look at it and at the clock: the
  # process waits for a file that probe_done's first sleep makes.
  rm -f "$W/go"
  bash -c 'until [[ -e $1 ]]; do sleep 0.02; done' _ "$W/go" &
  X_PROBE=$!
  PIDS+=("$X_PROBE")
  sleep() {
    : >"$W/go"
    command sleep "$@"
  }
  probe_done X 60 || fail "probe_done X 60 gave up on a process that ended after its first look (the wall clock stepped by $step s)"
  unset -f sleep
  [[ -e $W/go ]] || fail "the process ended before probe_done looked at it: this check shows nothing"
  unread "probe_done"
  # And it gives up on one that doesn't end, after its seconds of the machine's clock.
  command sleep 600 &
  Y_PROBE=$!
  PIDS+=("$Y_PROBE")
  t0=$(mono_ms)
  if probe_done Y 1; then fail "probe_done Y 1 was true of a process that hasn't ended"; fi
  ms=$(($(mono_ms) - t0))
  ((ms >= 1000)) || fail "probe_done Y 1 gave up after $ms ms of the machine's clock (the wall clock stepped by $step s)"
  unread "probe_done"
  kill "$Y_PROBE"

  # ms_since counts a duration of 0.3 s as about that, whatever the wall clock does between.
  t0=$(stamp)
  command sleep 0.3
  ms=$(ms_since "$t0")
  ((ms >= 290 && ms < 1000)) || fail "ms_since counted $ms ms of a sleep of 300 ms while the wall clock stepped by $step s"
done

# With no step, us_since counts on the wall clock, to the µs, and the machine's clock agrees.
stepping 0
t0=$(stamp)
command sleep 0.3
us=$(us_since "$t0")
((us >= 300000 && us < 1000000)) || fail "us_since counted $us µs of a sleep of 300 ms"
# And a reading of `date` alone isn't a stamp: ms_since refuses it, rather than count from it.
if (ms_since "$(date +%s%N)") 2>"$W/since.err"; then fail "ms_since took a reading of date alone"; fi # wall clock: the old way, refused
grep -q "take a reading of stamp" "$W/since.err" || fail "ms_since of a reading of date alone: $(cat "$W/since.err")"
echo "ok: wait_for and probe_done keep their deadlines, and ms_since its durations, while the wall clock steps forwards and backwards"
