#!/usr/bin/env bash
# tools/vm-pauses, the recorder of the host's whole-VM pauses that every check run has
# (<run>/logs/vm-pauses.log): a gap in its ticks is recorded with its kind, recorders that share a
# log take turns and write one header, a recorder ends with its parent, and `during` names the
# pauses that overlapped a stretch of time.
#
# A pause here is `kill -STOP` of the recorder: the other tasks run meanwhile, so it is recorded as
# the recorder's alone. The whole VM can't be stopped from inside it: that kind is read from a
# made-up /proc where no task ran (--proc). The stops' lengths are what is tested, not waits; what
# the test waits for, it waits for with a deadline.
set -euo pipefail
# fail, and mono_ms: the deadlines here are on the machine's clock, as every check's.
source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"
T=$REPO_ROOT/tools/vm-pauses
W=$(mktemp -d "${GATE_TMP:?}/vm-pauses.XXXXXX")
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
# gone SECONDS PID: waits until the process has ended.
gone() {
  local end=$(($(mono_ms) + $1 * 1000))
  while kill -0 "$2" 2>/dev/null; do
    (($(mono_ms) < end)) || fail "pid $2 still runs after $1 s"
    sleep 0.05
  done
}
# free LOG: no recorder holds it.
free() { python3 -I -c 'import fcntl, sys; fcntl.flock(open(sys.argv[1]), fcntl.LOCK_EX | fcntl.LOCK_NB)' "$1" 2>/dev/null; }

# A recorder held still for 1.5 s: a line, its length, and that other tasks ran meanwhile.
log=$W/one.log
python3 -I "$T" record "$log" --gap 1 &
a=$!
pids+=("$a")
until_in 10 "$log" '^# vm-pauses: a line for each gap of 1 s or more between ticks of 0.1 s'
kill -STOP "$a"
sleep 1.5
kill -CONT "$a"
until_in 10 "$log" ' paused '
line=$(grep ' paused ' "$log" | tail -n1)
[[ $line =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:.]+[-+][0-9:]+\ paused\ ([0-9.]+)\ s\ \(real\ clock\ ([0-9.]+)\ s\):\ only\ the\ recorder\ stood\ still,\ [1-9][0-9]*\ other\ tasks\ ran\ \(.+\)$ ]] ||
  fail "the pause's line is: $line"
awk -v s="${BASH_REMATCH[1]}" 'BEGIN { exit !(s >= 1.5) }' || fail "a 1.5 s stop was recorded as ${BASH_REMATCH[1]} s"

# SIGTERM ends it, quietly and at once, and lets the log go.
kill "$a"
rc=0
wait "$a" || rc=$?
((rc == 0)) || fail "SIGTERM ended the recorder with $rc"
free "$log" || fail "the recorder that ended still holds its log"

# Two recorders on one log: the second waits, writes no second header, and records once the
# first has ended. (A line count would fail in a real pause of the VM, which either records.)
log=$W/two.log
python3 -I "$T" record "$log" --gap 1 &
a=$!
pids+=("$a")
until_in 10 "$log" '^# vm-pauses'
python3 -I "$T" record "$log" --gap 1 &
b=$!
pids+=("$b")
kill "$a"
wait "$a" || true
# The second holds the log now (tried again until a deadline: it takes it as the first lets go).
end=$(($(mono_ms) + 10000))
while free "$log"; do
  (($(mono_ms) < end)) || fail "the second recorder didn't take the log over"
  sleep 0.05
done
kill -STOP "$b"
sleep 1.5
kill -CONT "$b"
until_in 10 "$log" ' paused '
[[ $(grep -c '^# vm-pauses' "$log") == 1 ]] || fail "two headers: $(cat "$log")"
kill "$b"
wait "$b" || true

# SIGTERM as it starts ends it too, even inside a weakref callback of an import, where Python drops
# an exception: it doesn't go on to wait for a log another holds, as one did past its check's end.
log=$W/starting.log
python3 -I "$T" record "$log" --gap 1 &
a=$!
pids+=("$a")
until_in 10 "$log" '^# vm-pauses'
python3 -I - "$T" "$log" <<'PY' &
import os, runpy, signal, sys, weakref

class Thing: pass
thing = Thing()
told = weakref.ref(thing, lambda _: os.kill(os.getpid(), signal.SIGTERM))

class AtImport:
    def find_spec(self, name, path=None, target=None):
        global thing
        if name == "argparse":
            thing = None

sys.modules.pop("argparse", None)
sys.meta_path.insert(0, AtImport())
sys.argv = [sys.argv[1], "record", sys.argv[2]]
runpy.run_path(sys.argv[0], run_name="__main__")
PY
b=$!
pids+=("$b")
gone 10 "$b"
free "$log" && fail "the first recorder let its log go: the second had nothing to wait for"
kill "$a"
wait "$a" || true

# It ends when its parent does, whether it holds the log or waits for it.
log=$W/parent.log
bash -c "python3 -I '$T' record '$log' & echo \$! >'$W/child'; until grep -q vm-pauses '$log' 2>/dev/null; do sleep 0.05; done"
gone 10 "$(cat "$W/child")"
free "$log" || fail "the recorder whose parent ended still holds its log"

# No other task ran inside the gap: the whole VM stopped.
mkdir "$W/proc"
log=$W/vm.log
python3 -I "$T" record "$log" --gap 1 --proc "$W/proc" &
a=$!
pids+=("$a")
until_in 10 "$log" '^# vm-pauses'
kill -STOP "$a"
sleep 1.5
kill -CONT "$a"
until_in 10 "$log" ' paused [0-9.]+ s \(real clock [0-9.]+ s\): the whole VM stopped, no other task ran$'
kill "$a"
wait "$a" || true

# `during`: the pauses that overlapped FROM to TO, by their start and length, and none outside.
log=$W/during.log
{
  echo "# vm-pauses: a line for each gap of 2 s or more between ticks of 0.1 s (tools/vm-pauses)"
  echo "2026-11-30T14:00:00.000-06:00 paused 15.0 s (real clock 15.0 s): the whole VM stopped, no other task ran"
  echo "2026-11-30T15:00:00.000-06:00 paused 3.0 s (real clock 3.0 s): only the recorder stood still, 9 other tasks ran (bash 9)"
} >"$log"
at() { date -d "$1" +%s.%N; }
out=$(python3 -I "$T" during "$log" "$(at '2026-11-30T14:00:10-06:00')" "$(at '2026-11-30T14:30:00-06:00')")
grep -q '^vm-pauses: 1 pause(s) while this ran (' <<<"$out" || fail "a pause that ended inside the stretch: $out"
grep -qF '  2026-11-30T14:00:00.000-06:00 paused 15.0 s' <<<"$out" || fail "the overlapping pause's line isn't named: $out"
out=$(python3 -I "$T" during "$log" "$(at '2026-11-30T13:00:00-06:00')" "$(at '2026-11-30T16:00:00-06:00')")
grep -q '^vm-pauses: 2 pause(s) while this ran (' <<<"$out" || fail "a stretch with both pauses in it: $out"
out=$(python3 -I "$T" during "$log" "$(at '2026-11-30T14:00:16-06:00')" "$(at '2026-11-30T14:59:59-06:00')")
grep -q '^vm-pauses: no pause while this ran (' <<<"$out" || fail "a stretch between the pauses: $out"
out=$(python3 -I "$T" during "$W/missing.log" 1 2)
grep -q '^vm-pauses: nothing recorded from .*: no ' <<<"$out" || fail "no log: $out"

# Slow stretches, read from a made-up /proc whose counters a writer advances every 50 ms: the CPUs
# ran 50 ms, ready tasks waited 400 ms for one (9 to a CPU: ready work ran 9 times slower) while
# $W/phase says slow, and none while it says calm; a task "hog" took the CPU meanwhile. The work's
# timing is off (--untimed): the host's real speed would read as well, and isn't the test's.
mkdir -p "$W/slow/4242"
echo slow >"$W/phase"
python3 -I - "$W/slow" "$W/phase" <<'PY' &
import os, sys, time
proc, phase = sys.argv[1], sys.argv[2]
ran = waited = busy = idle = hog = 0
def put(name, text):
    with open(f"{proc}/{name}.new", "w") as f:
        f.write(text)
    os.replace(f"{proc}/{name}.new", f"{proc}/{name}")
while os.getppid() != 1:
    slow = open(phase).read().strip() == "slow"
    ran += 50_000_000
    waited += 400_000_000 if slow else 0
    busy += 20 if slow else 2
    idle += 0 if slow else 18
    hog += 5 if slow else 0
    put("schedstat", f"version 17\ntimestamp 1\ncpu0 0 0 0 0 0 0 {ran} {waited} 1\n")
    put("stat", f"cpu  {busy} 0 0 {idle} 0 0 0 0 0 0\n")
    put("4242/stat", f"4242 (hog) R 1 1 1 0 -1 0 0 0 0 0 {hog} 0 0 0 20 0 1 0 1 1 1\n")
    time.sleep(0.05)
PY
writer=$!
pids+=("$writer")
until_in 10 "$W/slow/schedstat" '^cpu0'
# A stretch that ends: slow for 1 s, then calm. Its line: how much slower, by which kind, and who
# (the CPUs busy for its readings, the first calm one too, as the stretch ends on it).
log=$W/slow.log
python3 -I "$T" record "$log" --proc "$W/slow" --untimed --every 0.1 --slow-for 0.5 &
a=$!
pids+=("$a")
until_in 10 "$log" '^# vm-pauses'
sleep 1
echo calm >"$W/phase"
until_in 10 "$log" ' slow '
line=$(grep ' slow ' "$log")
[[ $line =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:.]+[-+][0-9:]+\ slow\ ([0-9.]+)\ s:\ ready\ work\ ran\ 9\.0×\ slower\ \(the\ waits\ for\ a\ CPU\ 9\.0×,\ the\ host\'s\ speed\ 1\.0×\)\;\ the\ CPUs\ [0-9]+\ %\ busy\;\ the\ most\ CPU:\ hog\ [0-9.]+\ cores$ ]] ||
  fail "the slow stretch's line is: $line"
awk -v s="${BASH_REMATCH[1]}" 'BEGIN { exit !(s >= 0.5) }' || fail "a 1 s stretch was recorded as ${BASH_REMATCH[1]} s"
# Calm, it writes nothing more; and ended now, it has no stretch open to write.
kill "$a"
wait "$a" || true
[[ $(grep -c ' slow ' "$log") == 1 ]] || fail "a calm recorder wrote another stretch: $(cat "$log")"

# A long stretch is written in pieces (--chunk) while it lasts, and what is open as the recorder
# ends: a check that fails inside one finds it at once.
echo slow >"$W/phase"
log=$W/chunks.log
python3 -I "$T" record "$log" --proc "$W/slow" --untimed --every 0.1 --slow-for 0.5 --chunk 0.8 &
a=$!
pids+=("$a")
until_in 10 "$log" ' slow '
kill "$a"
rc=0
wait "$a" || rc=$?
((rc == 0)) || fail "SIGTERM inside a slow stretch ended the recorder with $rc"
n=$(grep -c ' slow ' "$log")
((n >= 2)) || fail "the stretch open as the recorder ended wasn't written: $(cat "$log")"
kill "$writer"

# `during` names the slow stretches that overlapped, beside the pauses, and says when none did.
log=$W/during-slow.log
{
  echo "# vm-pauses: a line for each gap of 2 s or more between ticks of 0.1 s (tools/vm-pauses)"
  echo "2026-12-03T08:04:10.000-06:00 slow 30.0 s: ready work ran 5.2× slower (the waits for a CPU 4.9×, the host's speed 1.1×); the CPUs 99 % busy; the most CPU: chrome-headless 1.92 cores"
} >"$log"
out=$(python3 -I "$T" during "$log" "$(at '2026-12-03T08:04:30-06:00')" "$(at '2026-12-03T08:05:00-06:00')")
grep -q '^vm-pauses: no pause while this ran (' <<<"$out" || fail "a log of a slow stretch alone: $out"
grep -q '^vm-pauses: the machine ran slow while this ran, 1 line(s):$' <<<"$out" || fail "an overlapping slow stretch isn't said: $out"
grep -qF '  2026-12-03T08:04:10.000-06:00 slow 30.0 s: ready work ran 5.2×' <<<"$out" || fail "the slow stretch's line isn't named: $out"
out=$(python3 -I "$T" during "$log" "$(at '2026-12-03T08:04:41-06:00')" "$(at '2026-12-03T08:06:00-06:00')")
grep -q '^vm-pauses: no slow stretch while this ran$' <<<"$out" || fail "a stretch after the slow one: $out"

# Nonsense is refused.
rc=0
python3 -I "$T" record "$W/x.log" --gap 1 --tick 2 2>/dev/null || rc=$?
((rc == 2)) || fail "a tick longer than the gap: exit $rc, not 2"
rc=0
python3 -I "$T" record "$W/x.log" --slow 1 2>/dev/null || rc=$?
((rc == 2)) || fail "a slow stretch of 1 times: exit $rc, not 2"
echo ok
