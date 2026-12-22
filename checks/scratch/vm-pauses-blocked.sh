#!/usr/bin/env bash
# tools/vm-pauses records a task that waited in the kernel, unable to run (state D), for 2 s or more,
# and how much of that time tasks waited for the disk (seen once: a browser's new
# page took 29 s, its browser used 0.26 s of CPU in them, and the log said "no pause").
#
# A real wait first: glibc's posix_spawn keeps its caller in the kernel, in state D, until the child
# it cloned runs its file actions, and the child's first is to open a FIFO with no writer. Then the
# rest from a made-up /proc (--proc), whose task the test holds in D or lets run: the line for each
# process, its longest thread's, a task that waits again and again (a writer's every write) isn't
# one wait, a kernel thread is no line, a pause of the whole VM isn't the wait's, and `during`.
set -euo pipefail
# fail, and mono_ms: the deadlines here are on the machine's clock, as every check's.
source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"
T=$REPO_ROOT/tools/vm-pauses
W=$(mktemp -d "${GATE_TMP:?}/vm-pauses-blocked.XXXXXX")
pids=()
trap 'for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done' EXIT

# until_in SECONDS FILE PATTERN: waits until FILE has a line matching PATTERN (grep -E).
until_in() {
  local end=$(($(mono_ms) + $1 * 1000))
  until grep -Eq -- "$3" "$2" 2>/dev/null; do
    (($(mono_ms) < end)) || fail "no line matching '$3' in $2 within $1 s: $(cat "$2" 2>/dev/null)"
    sleep 0.05
  done
}
# state PID: the process's state letter (/proc/PID/stat).
state() { python3 -I -c 'import sys; t = open(f"/proc/{sys.argv[1]}/stat").read(); print(t[t.rindex(")") + 2])' "$1" 2>/dev/null || echo gone; }
STAMP='[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:.]+[-+][0-9:]+'

# hold.py FIFO: named held-in-d, it spawns a child whose first act opens FIFO for reading.
cat >"$W/hold.py" <<'EOF'
import ctypes, os, sys

ctypes.CDLL(None).prctl(15, b"held-in-d", 0, 0, 0)  # PR_SET_NAME
os.posix_spawn(sys.executable, [sys.executable, "-c", ""], os.environ,
               file_actions=[(os.POSIX_SPAWN_OPEN, 3, sys.argv[1], os.O_RDONLY, 0)])
EOF

# The real kernel: a process held in D for 2.5 s, then let go. One line, with its name and pid, the
# wait, and the disk's share of it. The made-up name tells its line from any other task's: a real
# machine may have its own.
real_wait() {
  local pids=()
  trap 'for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done' EXIT
  fifo=$W/fifo
  mkfifo "$fifo"
  log=$W/real.log
  python3 -I "$T" record "$log" --gap 1 --every 0.2 &
  r=$!
  pids+=("$r")
  until_in 10 "$log" '^# vm-pauses'
  python3 -I "$W/hold.py" "$fifo" &
  h=$!
  pids+=("$h")
  end=$(($(mono_ms) + 10000))
  until [[ $(state "$h") == D ]]; do
    (($(mono_ms) < end)) || fail "posix_spawn's caller never waited in state D: $(state "$h")"
    sleep 0.05
  done
  sleep 2.5
  exec 3>"$fifo"
  exec 3>&-
  wait "$h" || fail "the held process failed once let go"
  until_in 10 "$log" ' blocked .*held-in-d'
  kill "$r"
  wait "$r" || true
  line=$(grep ' blocked .*held-in-d' "$log")
  [[ $line =~ ^$STAMP\ blocked\ ([0-9.]+)\ s:\ held-in-d\ \(pid\ $h\)\ waited\ that\ long\ in\ the\ kernel\ and\ couldn\'t\ run\;\ tasks\ waited\ for\ the\ disk\ [0-9]+\ %\ of\ that\ time,\ all\ of\ them\ at\ once\ [0-9]+\ %$ ]] ||
    fail "the real wait's line is: $line ($(cat "$log"))"
  # Read every 0.2 s: the wait seen is the 2.5 s less up to two readings' time.
  awk -v s="${BASH_REMATCH[1]}" 'BEGIN { exit !(s >= 2.0 && s <= 3.5) }' || fail "a wait of 2.5 s was recorded as ${BASH_REMATCH[1]} s"
  [[ $(grep -c ' blocked .*held-in-d' "$log") == 1 ]] || fail "one wait, more than one line: $(cat "$log")"
}

# The made-up /proc: process 100 "app", its threads 100 and 101; process 200 "kworker/u8:1", a
# kernel thread; the disk's pressure, which the writer advances 0.5 s each 1 s (50 %), and all of
# the tasks' 0.1 s (10 %). set.py PROC STATE100 SWITCHES100 STATE101 SWITCHES101 writes them.
cat >"$W/set.py" <<'EOF'
import os, sys

proc, s100, n100, s101, n101 = sys.argv[1:6]
KTHREAD = 0x00200000


def put(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path + ".new", "w") as f:
        f.write(text)
    os.replace(path + ".new", path)


def task(pid, tid, name, state, switches, flags=0):
    base = f"{proc}/{pid}/task/{tid}"
    fields = [state, "1", str(pid), str(pid), "0", "-1", str(flags)] + ["0"] * 40
    put(f"{base}/stat", f"{tid} ({name}) " + " ".join(fields) + "\n")
    put(f"{base}/status", f"Name:\t{name}\nvoluntary_ctxt_switches:\t{switches}\nnonvoluntary_ctxt_switches:\t1\n")
    put(f"{base}/comm", name + "\n")


put(f"{proc}/100/comm", "app\n")
task(100, 100, "app", s100, n100)
task(100, 101, "app-worker", s101, n101)
put(f"{proc}/200/comm", "kworker/u8:1\n")
task(200, 200, "kworker/u8:1", "D", 5, KTHREAD)
EOF
# The writer: the disk's pressure, advanced every 0.1 s as above, until killed.
cat >"$W/pressure.py" <<'EOF'
import os, sys, time

proc, start = sys.argv[1], time.monotonic()
while True:
    us = (time.monotonic() - start) * 1e6
    with open(f"{proc}/pressure/io.new", "w") as f:
        f.write(f"some avg10=0.00 avg60=0.00 avg300=0.00 total={int(us * 0.5)}\n"
                f"full avg10=0.00 avg60=0.00 avg300=0.00 total={int(us * 0.1)}\n")
    os.replace(f"{proc}/pressure/io.new", f"{proc}/pressure/io")
    time.sleep(0.1)
EOF
# fake NAME: sets proc to a made-up /proc of that name, its tasks running, its writer started.
fake() {
  proc=$W/$1
  mkdir -p "$proc/pressure"
  python3 -I "$W/set.py" "$proc" R 1 R 1
  python3 -I "$W/pressure.py" "$proc" &
  pids+=("$!")
}

# Both threads of "app" wait 2 s and 3 s, the same wait each: one line, the longest thread's, and the
# other counted. The kernel thread in D throughout is no line. The disk's share is the writer's.
one_wait() {
  local pids=()
  trap 'for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done' EXIT
  fake one
  log=$W/one.log
  python3 -I "$T" record "$log" --proc "$proc" --untimed --gap 1.5 --every 0.1 &
  r=$!
  pids+=("$r")
  until_in 10 "$log" '^# vm-pauses'
  python3 -I "$W/set.py" "$proc" D 7 D 9
  sleep 2
  python3 -I "$W/set.py" "$proc" D 7 R 10
  sleep 1
  python3 -I "$W/set.py" "$proc" R 8 R 10
  until_in 10 "$log" ' blocked '
  kill "$r"
  wait "$r" || true
  line=$(grep ' blocked ' "$log")
  [[ $(grep -c ' blocked ' "$log") == 1 ]] || fail "one process's wait, more than one line: $(cat "$log")"
  [[ $line =~ ^$STAMP\ blocked\ ([0-9.]+)\ s:\ app\ \(pid\ 100\),\ and\ 1\ more\ of\ its\ threads\ waited\ that\ long\ in\ the\ kernel\ and\ couldn\'t\ run\;\ tasks\ waited\ for\ the\ disk\ ([0-9]+)\ %\ of\ that\ time,\ all\ of\ them\ at\ once\ ([0-9]+)\ %$ ]] ||
    fail "the made-up wait's line is: $line"
  awk -v s="${BASH_REMATCH[1]}" 'BEGIN { exit !(s >= 2.6 && s <= 3.5) }' || fail "a wait of 3 s was recorded as ${BASH_REMATCH[1]} s"
  awk -v a="${BASH_REMATCH[2]}" -v b="${BASH_REMATCH[3]}" 'BEGIN { exit !(a >= 40 && a <= 60 && b >= 5 && b <= 15) }' ||
    fail "the disk's share was 50 % and 10 %, recorded as ${BASH_REMATCH[2]} % and ${BASH_REMATCH[3]} %"
  if grep -q 'kworker' "$log"; then
    fail "a kernel thread's wait was recorded: $(cat "$log")"
  fi
}

# A thread in D at every reading that ran between them (its count of switches moves: a writer's
# every write, each short) is no line. Nor is the open wait of one that was in D less than the gap
# as the recorder ends.
short_waits() {
  local pids=()
  trap 'for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done' EXIT
  fake many
  log=$W/many.log
  python3 -I "$T" record "$log" --proc "$proc" --untimed --gap 1.5 --every 0.1 &
  r=$!
  pids+=("$r")
  until_in 10 "$log" '^# vm-pauses'
  for n in $(seq 1 25); do
    python3 -I "$W/set.py" "$proc" D "$n" R 1
    sleep 0.1
  done
  python3 -I "$W/set.py" "$proc" R 30 D 2
  sleep 0.5
  kill "$r"
  wait "$r" || true
  if grep -q ' blocked ' "$log"; then
    fail "short waits, or one shorter than the gap, were recorded: $(cat "$log")"
  fi
}

# A recorder that ends while a long wait goes on writes it as it ends, saying so.
open_wait() {
  local pids=()
  trap 'for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done' EXIT
  fake open
  log=$W/open.log
  python3 -I "$T" record "$log" --proc "$proc" --untimed --gap 1 --every 0.1 &
  r=$!
  pids+=("$r")
  until_in 10 "$log" '^# vm-pauses'
  python3 -I "$W/set.py" "$proc" D 3 R 1
  sleep 1.6
  kill "$r"
  wait "$r" || true
  line=$(grep ' blocked ' "$log" || true)
  [[ $line =~ ^$STAMP\ blocked\ [0-9.]+\ s:\ app\ \(pid\ 100\)\ had\ waited\ that\ long\ in\ the\ kernel,\ and\ couldn\'t\ run\ yet,\ as\ the\ recorder\ ended\; ]] ||
    fail "the line of a wait open as the recorder ended is: $line ($(cat "$log"))"
}

# A pause of the whole VM (the stand-in: the recorder stopped, so that its ticks don't come) isn't
# the wait's: a thread in D through a pause of 2 s and 0.5 s after it is no line, the pause is one.
paused_wait() {
  local pids=()
  trap 'for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done' EXIT
  fake paused
  log=$W/paused.log
  python3 -I "$T" record "$log" --proc "$proc" --untimed --gap 1 --every 0.1 &
  r=$!
  pids+=("$r")
  until_in 10 "$log" '^# vm-pauses'
  python3 -I "$W/set.py" "$proc" D 3 R 1
  sleep 0.3
  kill -STOP "$r"
  sleep 2
  kill -CONT "$r"
  until_in 10 "$log" ' paused '
  sleep 0.5
  python3 -I "$W/set.py" "$proc" R 4 R 1
  sleep 0.3
  kill "$r"
  wait "$r" || true
  if grep -q ' blocked ' "$log"; then
    fail "a pause of the VM was recorded as a task's wait: $(cat "$log")"
  fi
}

# The cases go side by side: each has its own log and its own /proc, made-up or the real one.
waiting=()
for c in real_wait one_wait short_waits open_wait paused_wait; do
  "$c" &
  waiting+=("$!")
  pids+=("$!")
done
for p in "${waiting[@]}"; do
  wait "$p" || fail "a case failed: its message is above"
done

# `during` names the waits that overlapped, after the stalls, and nothing of one that didn't.
log=$W/during.log
{
  echo "# vm-pauses: a line for each gap of 2 s or more between ticks of 0.1 s (tools/vm-pauses)"
  echo "2026-12-19T17:33:31.150-06:00 blocked 29.0 s: chrome-headless-shell (pid 2602197) waited that long in the kernel and couldn't run; tasks waited for the disk 97 % of that time, all of them at once 12 %"
} >"$log"
at() { date -d "$1" +%s.%N; }
out=$(python3 -I "$T" during "$log" "$(at '2026-12-19T17:33:40-06:00')" "$(at '2026-12-19T17:34:10-06:00')")
grep -q '^vm-pauses: no pause while this ran (' <<<"$out" || fail "a log of a wait alone: $out"
grep -q '^vm-pauses: tasks waited in the kernel, unable to run, while this ran, 1 line(s):$' <<<"$out" || fail "an overlapping wait isn't said: $out"
grep -qF '  2026-12-19T17:33:31.150-06:00 blocked 29.0 s: chrome-headless-shell (pid 2602197)' <<<"$out" || fail "the wait's line isn't named: $out"
out=$(python3 -I "$T" during "$log" "$(at '2026-12-19T17:34:01-06:00')" "$(at '2026-12-19T17:35:00-06:00')")
grep -q 'in the kernel' <<<"$out" && fail "a stretch after the wait names it: $out"
echo ok
