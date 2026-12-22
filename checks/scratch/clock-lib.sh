# shellcheck shell=bash
# What clock.sh and checks/clock/stops.sh share: a stand-in `date`, and a quick stand-in of the
# machine's clock. Each sources the libs whose helpers it holds first.
#
# The helpers that wait or stop with a limit measure it on the machine's own clock (gate 00's
# mono_ms), not on the wall clock: the reference machine is a VM that its host pauses, and the wall
# clock is stepped forward over each pause while the processes' own timers didn't count it. And
# the durations that ms_since and us_since count follow the machine's clock when the wall clock
# steps.
#
# Here `date` is a stand-in whose every reading is 1,000 s further from the true time than its
# last (`stepping`), forwards or backwards. A helper that asked it would see its deadline pass at
# once, or never (the line's timeout then). No helper may ask it (`unread`). Nothing here is timed
# from above: a wait that must give up is only shown to have lasted its seconds of the machine's
# clock. Those that wait 2 s and more give up on a quick stand-in of the machine's clock
# (`quick`), which only mono_ms reads: so the lines keep to their seconds.
PIDS=()
# shellcheck disable=SC2154  # p is the loop's own
trap 'for p in "${PIDS[@]}"; do kill -KILL "$p" 2>/dev/null || true; done' EXIT

REAL_DATE=$(command -v date)
mkdir "$W/bin"
cat >"$W/bin/date" <<SH
#!/bin/sh
n=\$((\$(cat "$W/readings" 2>/dev/null || echo 0) + 1))
echo "\$n" >"$W/readings"
exec "$REAL_DATE" -d "@\$((\$("$REAL_DATE" +%s) + n * \$(cat "$W/step")))" "\$@"
SH
chmod +x "$W/bin/date"
PATH=$W/bin:$PATH

# stepping SECONDS: from now the wall clock steps by SECONDS at each reading, and none is counted.
stepping() {
  echo "$1" >"$W/step"
  rm -f "$W/readings"
}
# unread WHAT: fails if WHAT read the wall clock.
unread() {
  [[ ! -e $W/readings ]] || fail "$1 read the wall clock $(cat "$W/readings") times: its deadline follows the clock's steps"
}

# quick: from now mono_ms reads a clock 1 s further on at each reading; slow: the true one again.
eval "true_$(declare -f mono_ms)"
mono_ms() {
  if [[ -e $W/quick ]]; then
    echo $(($(<"$W/quick") + 1000)) >"$W/quick"
    cat "$W/quick"
  else
    true_mono_ms
  fi
}
quick() { true_mono_ms >"$W/quick"; }
slow() { rm -f "$W/quick"; }
# ended: a process in the background that ends at a TERM, after 0.2 s; its pid in BG.
ended() {
  rm -f "$W/ready"
  bash -c 'trap "sleep 0.2; exit 0" TERM; : >"$1"; while :; do sleep 0.05; done' _ "$W/ready" &
  BG=$!
  PIDS+=("$BG")
  wait_for 10 test -e "$W/ready" || fail "the process that ends at a TERM never set its trap"
}
# deaf: a process in the background that ignores a TERM; its pid in BG.
deaf() {
  bash -c 'trap "" TERM; exec sleep 600' &
  BG=$!
  PIDS+=("$BG")
  asleep() { [[ $(cat "/proc/$BG/comm" 2>/dev/null) == sleep ]]; }
  wait_for 10 asleep || fail "the process that ignores a TERM never got to its sleep"
}
# gave_up WHAT MS T0: WHAT gave up after MS of the (quick) machine's clock since T0.
gave_up() {
  local ms=$(($(mono_ms) - $3))
  ((ms >= $2)) || fail "$1 gave up after $ms ms of the machine's clock, before its $2 ms"
}

# The stand-in is the `date` a helper would find, and mono_ms is a clock that runs.
stepping 1000
a=$(date +%s) # wall clock: the stand-in's, under test
b=$(date +%s) # wall clock: the stand-in's, under test
((b - a >= 1000)) || fail "the stand-in date doesn't step: $a, then $b"
a=$(true_mono_ms)
[[ $a =~ ^[0-9]+$ ]] || fail "mono_ms printed '$a', not a count of milliseconds"
command sleep 0.2
b=$(true_mono_ms)
((b - a >= 200)) || fail "mono_ms read $a, then $b after a sleep of 200 ms"

never() { false; }
POLLS=0
third() {
  POLLS=$((POLLS + 1))
  ((POLLS >= 3))
}
