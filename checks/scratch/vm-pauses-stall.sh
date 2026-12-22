#!/usr/bin/env bash
# tools/vm-pauses records a stall of part of the machine: a new process that waits for a CPU while
# the recorder's own ticks come on time (seen once: the host stood part of the VM still, the
# supervisor's start of `salsa frame` took 7.4 s, and no pause was recorded).
#
# The host's CPUs can't be stopped from inside the VM: the stand-in is a new process that sleeps
# before it exits (--new-task-sleeps), which the recorder sees as it sees one that doesn't run. A
# real pause of the VM inside the test starts the new process's wait afresh, as it should: the
# test waits for a line with a deadline, and takes the second case again when a pause was recorded.
set -euo pipefail
# fail, and mono_ms: the deadlines here are on the machine's clock, as every check's.
source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"
T=$REPO_ROOT/tools/vm-pauses
W=$(mktemp -d "${GATE_TMP:?}/vm-pauses-stall.XXXXXX")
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
# free LOG: no recorder holds it.
free() { python3 -I -c 'import fcntl, sys; fcntl.flock(open(sys.argv[1]), fcntl.LOCK_EX | fcntl.LOCK_NB)' "$1" 2>/dev/null; }
# child_of SECONDS PID: the first child of the process, once it has one.
child_of() {
  local end=$(($(mono_ms) + $1 * 1000)) kids
  until kids=$(cat "/proc/$2/task/$2/children" 2>/dev/null) && [[ -n $kids ]]; do
    (($(mono_ms) < end)) || fail "pid $2 has no child after $1 s"
    sleep 0.05
  done
  echo "${kids%% *}"
}
STAMP='[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:.]+[-+][0-9:]+'

# A new process that runs 1.5 s late: one line, with its wait, the CPU it was on, and what that CPU
# and the others did in the part of the wait the recorder watched. The recorder itself wasn't
# late: no pause is recorded for it.
log=$W/late.log
python3 -I "$T" record "$log" --gap 1 --every 0.2 --new-task-sleeps 1.5 &
a=$!
pids+=("$a")
until_in 20 "$log" ' stalled '
line=$(grep ' stalled ' "$log" | head -n1)
[[ $line =~ ^$STAMP\ stalled\ ([0-9.]+)\ s:\ a\ new\ process\ waited\ that\ long\ to\ run\ while\ the\ recorder\ ticked\;\ on\ CPU\ [0-9]+,\ which\ did\ [0-9.]+\ s\ of\ work\ in\ the\ last\ [0-9.]+\ s\ of\ that ]] ||
  fail "the stall's line is: $line"
awk -v s="${BASH_REMATCH[1]}" 'BEGIN { exit !(s >= 1.5) }' || fail "a wait of 1.5 s was recorded as ${BASH_REMATCH[1]} s"
kill "$a"
wait "$a" || true

# A new process that runs at once is no line: a recorder left alone for a second and a half, its
# readings five a second.
log=$W/prompt.log
python3 -I "$T" record "$log" --gap 1 --every 0.2 &
a=$!
pids+=("$a")
until_in 10 "$log" '^# vm-pauses'
sleep 1.5
kill "$a"
wait "$a" || true
if grep -q ' stalled ' "$log" && ! grep -q ' paused ' "$log"; then
  fail "new processes that ran at once were recorded as late: $(cat "$log")"
fi

# The recorder ends while a new process still hasn't run: the line says so, and the recorder lets
# its log go though that process, which shares the lock, lives on. The 2 s are the wait that is
# recorded (over the gap of 1 s), not a wait for the recorder.
end=$(($(mono_ms) + 40000))
while :; do
  log=$W/ended.$(mono_ms).log
  python3 -I "$T" record "$log" --gap 1 --every 0.2 --new-task-sleeps 60 &
  a=$!
  pids+=("$a")
  kid=$(child_of 10 "$a")
  pids+=("$kid")
  sleep 2
  kill "$a"
  rc=0
  wait "$a" || rc=$?
  ((rc == 0)) || fail "SIGTERM with a new process still waiting ended the recorder with $rc"
  # A pause of the VM in those 2 s began the wait again: once more.
  grep -q ' paused ' "$log" || break
  kill "$kid" 2>/dev/null || true
  (($(mono_ms) < end)) || fail "a pause was recorded in every try: $(cat "$log")"
done
line=$(grep ' stalled ' "$log" || true)
[[ $line =~ ^$STAMP\ stalled\ ([0-9.]+)\ s:\ a\ new\ process\ hadn\'t\ run\ after\ that\ long,\ as\ the\ recorder\ ended,\ while\ the\ recorder\ ticked ]] ||
  fail "the line of a new process that hadn't run as the recorder ended is: $line ($(cat "$log"))"
awk -v s="${BASH_REMATCH[1]}" 'BEGIN { exit !(s >= 1.9) }' || fail "a wait of 2 s was recorded as ${BASH_REMATCH[1]} s"
kill -0 "$kid" 2>/dev/null || fail "the new process ended with the recorder: the lock wasn't tested"
free "$log" || fail "the recorder that ended left its log locked by the new process"
kill "$kid"

# `during` names the stalls that overlapped, after the pauses and the slow stretches, and says
# nothing of them when none did.
log=$W/during.log
{
  echo "# vm-pauses: a line for each gap of 2 s or more between ticks of 0.1 s (tools/vm-pauses)"
  echo "2026-12-06T09:42:27.344-06:00 stalled 7.4 s: a new process waited that long to run while the recorder ticked; on CPU 3, which did 0.0 s of work in the last 5.4 s of that, the other CPUs 5.1 s each"
} >"$log"
at() { date -d "$1" +%s.%N; }
out=$(python3 -I "$T" during "$log" "$(at '2026-12-06T09:42:30-06:00')" "$(at '2026-12-06T09:43:28-06:00')")
grep -q '^vm-pauses: no pause while this ran (' <<<"$out" || fail "a log of a stall alone: $out"
grep -q '^vm-pauses: part of the machine stood still while this ran, 1 line(s):$' <<<"$out" || fail "an overlapping stall isn't said: $out"
grep -qF '  2026-12-06T09:42:27.344-06:00 stalled 7.4 s: a new process waited' <<<"$out" || fail "the stall's line isn't named: $out"
out=$(python3 -I "$T" during "$log" "$(at '2026-12-06T09:42:35-06:00')" "$(at '2026-12-06T09:43:28-06:00')")
grep -q 'stood still' <<<"$out" && fail "a stretch after the stall names it: $out"
echo ok
