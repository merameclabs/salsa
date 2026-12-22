#!/usr/bin/env bash
# checks/clock/work-clock.sh, the clock a check's deadline counts a stop of the whole VM on:
# - Without a pause it keeps time with the machine's clock (mono_ms).
# - Its ticker stopped for 1.5 s, as a stop of the VM stops it (kill -STOP): a reading while it
#   is still stopped leaves the 1.5 s out, and so do the readings after it runs again; mono_ms counts
#   them. work_wait's deadline, on it, holds past the stop.
# - At a grain of 200 ms (work_clock DIR 200, for a limit of a second or two) a stop of 0.5 s, no
#   pause at the default's second, is one: left out while it lasts and after.
# - The ticker ends with the shell that started it.
set -euo pipefail
source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"
source "$REPO_ROOT/checks/clock/work-clock.sh"
W=$(mktemp -d "${GATE_TMP:-/tmp}/work-clock.XXXXXX")
trap 'kill -CONT "$WORK_CLOCK_PID" 2>/dev/null || :; rm -rf "$W"' EXIT
nap() { read -r -t "$1" -u "$fd" _ || :; } # a sleep with no process of its own
mkfifo "$W/nap"
exec {fd}<>"$W/nap"

work_clock "$W"
m0=$(mono_ms) w0=$(work_ms)
nap 0.5
dm=$(mono_since "$m0") dw=$(work_since "$w0")
((dw >= dm - 150 && dw <= dm + 50)) || fail "without a pause the work clock read $dw ms against the machine's $dm"
[[ $(work_paused) == 0 ]] || fail "pauses counted with none: $(work_paused)"
echo "ok: without a pause the work clock keeps the machine's time ($dw ms against $dm)"

m0=$(mono_ms) w0=$(work_ms)
kill -STOP "$WORK_CLOCK_PID"
nap 1.5
dm=$(mono_since "$m0") dw=$(work_since "$w0")
((dm >= 1500 && dw < 500)) || fail "its ticker stopped for $dm ms, the work clock read $dw ms"
kill -CONT "$WORK_CLOCK_PID"
nap 0.3
dm=$(mono_since "$m0") dw=$(work_since "$w0")
((dw < 800 && dw <= dm - 1100)) || fail "after the stop, $dm ms on the machine's clock were $dw ms on the work clock"
echo "ok: a stop of the ticker for 1.5 s is left out, read while it lasts and after ($dw ms of $dm)"

# work_wait holds a 1 s deadline past a 1.5 s stop, and gives up a second of work after.
m0=$(mono_ms)
# A stop of the VM stops the waiting shell too, so it reads the clock only after the stop.
( nap 0.2; kill -STOP "$WORK_CLOCK_PID" $$; nap 1.5; kill -CONT $$ "$WORK_CLOCK_PID" ) &
stopper=$!
never() { false; }
work_wait 1 never && fail "work_wait of never succeeded"
dm=$(mono_since "$m0")
wait "$stopper"
((dm >= 2300)) || fail "work_wait 1 gave up $dm ms after a 1.5 s stop began, before the second of work"
echo "ok: work_wait's 1 s doesn't count a 1.5 s stop ($dm ms in all)"

# A grain of 200 ms, on a ticker of its own: a stop of 0.5 s is a pause.
kill "$WORK_CLOCK_PID"
wait "$WORK_CLOCK_PID" 2>/dev/null || :
mkdir "$W/fine"
(work_clock "$W/fine" 0) 2>/dev/null && fail "work_clock took a grain of 0 ms"
work_clock "$W/fine" 200
[[ $(work_paused) == 0 ]] || fail "pauses counted with none at a grain of 200 ms: $(work_paused)"
m0=$(mono_ms) w0=$(work_ms)
kill -STOP "$WORK_CLOCK_PID"
nap 0.5
dm=$(mono_since "$m0") dw=$(work_since "$w0")
((dm >= 500 && dw < 250)) || fail "at a grain of 200 ms, its ticker stopped for $dm ms, the work clock read $dw ms"
kill -CONT "$WORK_CLOCK_PID"
nap 0.2
dm=$(mono_since "$m0") dw=$(work_since "$w0")
((dw <= dm - 300)) || fail "at a grain of 200 ms, after a 0.5 s stop, $dm ms on the machine's clock were $dw ms on the work clock"
echo "ok: at a grain of 200 ms a stop of 0.5 s is left out, read while it lasts and after ($dw ms of $dm)"

# The ticker ends with its shell.
mkdir "$W/sub"
bash -c 'source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"
  source "$REPO_ROOT/checks/clock/work-clock.sh"
  work_clock "$1"
  echo "$WORK_CLOCK_PID" >"$1/pid"' _ "$W/sub"
ticker=$(<"$W/sub/pid")
for ((i = 0; i < 20; i++)); do
  alive "$ticker" || break
  nap 0.1
done
! alive "$ticker" || fail "the ticker $ticker outlived its shell by 2 s"
echo "ok: the ticker ends with its shell"
