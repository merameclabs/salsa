#!/usr/bin/env bash
# What tools/checks/gate-line.sh does with a gate's scratch, on a made-up gate with runs and a
# "RAM" of its own (here a directory: where the scratch really is, is ram.sh's to check):
# a passing line's scratch is deleted, a failing line's is kept in the run's directory, what runs
# alone in a run of every check has its scratch there from the start, and the first line of a run
# deletes what killed runs left in RAM, and nothing else: not the scratch of a run that is still
# going beside it, which holds an flock on its <run>/running. Each line records the host's pauses into the run's
# logs/vm-pauses.log while it runs (tools/vm-pauses; checks/scratch/vm-pauses.sh tests the
# recorder), stops its recorder when it ends, and a failed one names the pauses that overlapped it.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
real=${REPO_ROOT:?}
W=$(mktemp -d "${GATE_TMP:?}/gate-line.XXXXXX")
mkdir -p "$W/root/checks/fake" "$W/runs"
cat >"$W/root/checks/fake/gate.sh" <<EOF
source "$real/tools/checks/gatelib.sh"
check pass -- bash -c 'echo "\$GATE_TMP" >"$W/seen"; echo made >"\$GATE_TMP/pass.txt"'
check fail -- bash -c 'echo "\$GATE_TMP" >"$W/seen"; echo made >"\$GATE_TMP/fail.txt"; mkfifo "\$GATE_TMP/fifo";
  mkdir "\$GATE_TMP/shut"; touch "\$GATE_TMP/shut/file"; chmod 0 "\$GATE_TMP/shut"; exit 1'
check paused -- bash -c 'printf "%s paused 3.0 s (real clock 3.0 s): the whole VM stopped, no other task ran\\n" "\$(date +%Y-%m-%dT%H:%M:%S.%3N%:z)" >>"\$GATE_RUN_DIR/logs/vm-pauses.log"; exit 1'
measure timed -- bash -c 'echo "\$GATE_TMP" >"$W/seen"; echo made >"\$GATE_TMP/timed.txt"; echo "{}"'
EOF

# line RUN NAME [disk]: the line NAME as `just gate` runs it, in the run RUN. Sets rc and out.
line() {
  mkdir -p "$W/runs/$1" "$W/ram/$1"
  rc=0
  out=$(env -u GATE_RUN_LOGS GATE_ROOT=$W/root GATE_RUN_DIR=$W/runs/$1 TMPDIR=$W/ram/$1 \
    bash "$real/tools/checks/gate-line.sh" checks/fake/gate.sh "${@:2}" 2>&1) || rc=$?
}
# free LOG: no recorder holds it (each takes an flock on it while it records).
free() { python3 -I -c 'import fcntl, sys; fcntl.flock(open(sys.argv[1]), fcntl.LOCK_EX | fcntl.LOCK_NB)' "$1" 2>/dev/null; }
ram() { echo "$W/ram/$1/gate-tmp/fake"; } # a run's scratch for the gate, in "RAM"
kept() { echo "$W/runs/$1/tmp/fake"; }    # and where a failure's is kept

# A passing line: its scratch was in RAM, is gone, and nothing was kept.
line r1 pass
((rc == 0)) || fail "a passing line exited $rc: $out"
[[ $(cat "$W/seen") == "$(ram r1)" ]] || fail "a check's GATE_TMP was $(cat "$W/seen"), not $(ram r1)"
[[ ! -e $(ram r1) ]] || fail "a passing line's scratch is still in RAM"
[[ ! -e $W/runs/r1/tmp ]] || fail "a passing line's scratch was kept: $(ls "$W/runs/r1/tmp")"
[[ $(readlink "$W/runs/r1/scratch") == "$W/ram/r1/gate-tmp" ]] || fail "<run>/scratch doesn't point at the run's scratch"

# A failing line: it fails, and its scratch is in the run's directory, whatever it left there.
line r1 fail
((rc != 0)) || fail "a failing line exited 0: $out"
[[ $(cat "$(kept r1)/fail.txt") == made ]] || fail "a failing line's scratch wasn't kept: $out"
[[ -p $(kept r1)/fifo ]] || fail "a fifo in the scratch wasn't kept as one"
[[ -e $(kept r1)/shut/file ]] || fail "what a directory of mode 0 held wasn't kept: $out"
[[ ! -e $(ram r1) ]] || fail "a failing line's scratch is still in RAM (it holds a directory of mode 0)"
grep -Fq "== scratch (the line failed): $(ram r1) is now $(kept r1)" <<<"$out" || fail "the log doesn't say where the scratch went: $out"
[[ -z $(ls -A "$W/ram/r1/gate-tmp") ]] || fail "a run's second line left in RAM: $(ls -A "$W/ram/r1/gate-tmp")"

# The run's record of the host's pauses: there, with one header at most however many lines wrote
# to it (a line that ends as fast as these may stop its recorder before it has written one), no
# recorder left holding it, and the failed line's log says that no pause overlapped it.
pauses=$W/runs/r1/logs/vm-pauses.log
[[ -f $pauses && $(grep -c '^# vm-pauses: ' "$pauses") -le 1 ]] || fail "the run's vm-pauses.log isn't there, or has two headers: $(cat "$pauses")"
free "$pauses" || fail "a recorder still holds $pauses after its line ended"
grep -Fq "== vm-pauses: no pause while this ran (" <<<"$out" || fail "the failed line's log doesn't say whether a pause overlapped it: $out"
! grep -q Terminated <<<"$out" || fail "stopping the recorder printed to the line's log: $out"
# A pause recorded long before the line isn't named; one recorded while it ran is.
echo "2026-01-01T00:00:00.000+00:00 paused 15.0 s (real clock 15.0 s): the whole VM stopped, no other task ran" >>"$pauses"
line r1 paused
((rc != 0)) || fail "the line that fails in a pause exited 0: $out"
grep -Fq "== vm-pauses: 1 pause(s) while this ran (" <<<"$out" || fail "a pause while the line ran wasn't named in its log: $out"
grep -Eq "^  [0-9T:.+-]+ paused 3.0 s \(real clock 3.0 s\): the whole VM stopped" <<<"$out" || fail "the pause's own line isn't in the log: $out"
! grep -q 2026-01-01 <<<"$out" || fail "a pause from before the line ran was named: $out"
free "$pauses" || fail "a recorder still holds $pauses after a failed line"

# A line after it that passes leaves the failure's evidence alone; GATE_KEEP_TMP keeps a pass's too.
line r1 pass
[[ -e $(kept r1)/fail.txt && ! -e $(kept r1)/pass.txt ]] || fail "a later pass changed what the failure left"
GATE_KEEP_TMP=1 line r1 pass
((rc == 0)) && [[ -e $(kept r1)/pass.txt && ! -e $(ram r1) ]] || fail "GATE_KEEP_TMP=1 didn't keep a passing line's scratch: $out"

# What runs alone in a run of every check: its scratch is in the run's directory, and stays.
line r1 timed disk
((rc == 0)) || fail "the measure exited $rc: $out"
[[ $(cat "$W/seen") == "$(kept r1)" ]] || fail "with \`disk\`, GATE_TMP was $(cat "$W/seen"), not $(kept r1)"
[[ -e $(kept r1)/timed.txt ]] || fail "with \`disk\`, the scratch was deleted"

# A line that was killed (at its check's timeout) left its scratch in RAM: the gate's next line keeps it.
mkdir -p "$(ram r1)"
echo left >"$(ram r1)/killed.txt"
line r1 pass
((rc == 0)) && [[ -e $(kept r1)/killed.txt && ! -e $(ram r1) ]] || fail "a killed line's scratch wasn't kept: $out"

# A run that was killed left its scratch in RAM: the first line of the next run deletes it, with
# its link, and leaves alone what that run kept on the disk and what a link of another kind names.
mkdir -p "$(ram r1)" "$W/runs/r0" "$W/precious"
echo left >"$(ram r1)/stale.txt"
ln -s "$W/precious" "$W/runs/r0/scratch"
line r2 pass
((rc == 0)) || fail "the next run's first line exited $rc: $out"
[[ ! -e $W/ram/r1/gate-tmp && ! -L $W/runs/r1/scratch ]] || fail "a killed run's scratch is still in RAM"
[[ -e $(kept r1)/fail.txt ]] || fail "what the earlier run kept on the disk was deleted"
[[ -d $W/precious && ! -L $W/runs/r0/scratch ]] || fail "a link that names no scratch: its directory was deleted, or the link stayed"
[[ -L $W/runs/r2/scratch ]] || fail "the new run has no <run>/scratch"
# A run that is still going beside this one (it holds an flock on its <run>/running) keeps its
# scratch in RAM, and its link. Once it has
# ended (the flock is gone, the file may be left by a run that was killed), the next run's first
# line deletes it as any other.
mkdir -p "$W/runs/r3" "$W/ram/r3/gate-tmp/fake"
echo live >"$W/ram/r3/gate-tmp/fake/live.txt"
ln -s "$W/ram/r3/gate-tmp" "$W/runs/r3/scratch"
: >"$W/runs/r3/running"
python3 -I -c 'import fcntl, sys, time
f = open(sys.argv[1])
fcntl.flock(f, fcntl.LOCK_EX)
open(sys.argv[2], "w").close()
time.sleep(300)' "$W/runs/r3/running" "$W/r3-held" &
going=$!
trap 'kill "$going" 2>/dev/null || true' EXIT
for _ in $(seq 200); do [[ -e $W/r3-held ]] && break; sleep 0.05; done
[[ -e $W/r3-held ]] || fail "the stand-in for a run in progress didn't take its lock"
line r4 pass
((rc == 0)) || fail "a run's first line beside a run in progress exited $rc: $out"
[[ -e $W/ram/r3/gate-tmp/fake/live.txt && -L $W/runs/r3/scratch ]] || fail "the scratch of a run that is still going was deleted by another run's first line"
kill "$going" && wait "$going" 2>/dev/null || true
line r5 pass
((rc == 0)) || fail "the next run's first line exited $rc: $out"
[[ ! -e $W/ram/r3/gate-tmp && ! -L $W/runs/r3/scratch ]] || fail "the scratch of a run that has ended (its lock is gone) is still in RAM"
# Its later lines delete nothing of its own, and what the run kept can be deleted.
mkdir -p "$W/ram/r2/gate-tmp/other"
line r2 pass
[[ -d $W/ram/r2/gate-tmp/other ]] || fail "a later line deleted another gate's scratch of its own run"
rm -r "$W/runs/r1/tmp" || fail "what a failed line kept can't be deleted"
echo ok
