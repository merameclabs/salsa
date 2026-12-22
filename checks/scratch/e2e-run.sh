#!/usr/bin/env bash
# What `just e2e` (tools/e2e-run/e2e-run) keeps, with an `npm` that writes down what
# it was given and fails as Playwright does when told to:
# - each run in a directory of its own, named in its first line and its last: its output (the
#   servers' logs are on its stderr), Playwright's outputDir and the host's pauses while it ran.
#   Playwright empties its outputDir as it starts, so with one (web/test-results) the next run
#   deleted the failure it was run again for;
# - a failure's lines naming each failed try beside its directory and the pauses that overlapped
#   that try (not those of the rest of the run), and on a cluster the nodes its front sent that
#   try's connections to; a failure outside the tests saying so;
# - the newest runs kept, no more than a size, the run itself always;
# - a caller's own --output and --reporter left as given, and --last-failed reading the last run's;
# - a SIGTERM to it passed to the suite, and what it left still said;
# - its end when the suite's ends: an npm SIGKILLed (as npm passes on its runner's) whose servers
#   still hold the pipe, one in a session of its own, one deaf to SIGTERM, one an orphan, ended
#   within seconds and named, its last words kept, and the signal said. It waited on the pipe
#   forever before; a passing run's leftover is ended too, its exit still 0.
set -euo pipefail
source "${REPO_ROOT:?}/checks/00-walking-skeleton/lib.sh" # fail, mono_ms, mono_since
real=$REPO_ROOT
W=$(mktemp -d "${GATE_TMP:?}/e2e-run.XXXXXX")
mkdir -p "$W/bin"
# The npm writes down its arguments and its SALSA_E2E_FAILURES, prints a server's log line on
# stderr, and acts as $W/mode says: pass, fail (a test fails as the reporter would record it, with
# a pause of the host's inside that try and another after it), setup (fails before any test), big
# (passes, leaving 2 kB), sleep (waits to be stopped), killed (starts servers that hold its output,
# then is SIGKILLed), leak (passes, leaving a process that doesn't hold it). Each process it leaves
# writes its pid to $W/left.
cat >"$W/bin/npm" <<EOF2
#!/usr/bin/env bash
{
  printf 'arg=%s\n' "\$@"
  echo "failures=\${SALSA_E2E_FAILURES:-}"
} >"$W/npm.txt"
echo 'WARN salsa: a server line on stderr' >&2
out=
for arg; do [[ \$arg == --output=* ]] && out=\${arg#--output=}; done
mode=\$(cat "$W/mode")
if [[ -n \$out ]]; then
  [[ -f \$out/.last-run.json ]] && cp "\$out/.last-run.json" "$W/last-run-seen.json"
  rm -rf "\$out" && mkdir -p "\$out"
  echo "{\"status\": \"\$mode\"}" >"\$out/.last-run.json"
fi
case \$mode in
pass) echo '  1 passed'; exit 0 ;;
big) head -c 2000 /dev/zero >"\$out/big.bin"; exit 0 ;;
setup) echo 'Error in global setup' >&2; exit 1 ;;
sleep) exec sleep 30 ;;
killed)
  sleep 300 & echo \$! >>"$W/left"
  setsid bash -c 'echo \$\$ >>"\$1"; exec sleep 301' - "$W/left" & # a session of its own
  bash -c 'trap "" TERM; echo \$\$ >>"\$1"; sleep 302' - "$W/left" &
  ( sleep 303 & echo \$! >>"$W/left" ) # its parent gone at once: an orphan
  ( sleep 0.5; echo 'WARN salsa: a server line after the runner died' >&2 ) &
  echo 'Running 3 tests using 1 worker'
  sleep 0.2
  kill -KILL \$\$ ;;
leak) sleep 304 >/dev/null 2>&1 & echo \$! >>"$W/left"; exit 0 ;;
esac
dir=\$out/focus-race-chromium-repeat1
mkdir -p "\$dir"
printf '# Test info\\n\\n- Name: focus.spec.ts >> the dialog keeps focus\\n' >"\$dir/error-context.md"
echo trace >"\$dir/trace.zip"
now=\$(date +%s.%N) # wall clock: the reporter's times and vm-pauses.log's lines are on it
# The try ran for the next 0.1 s; the host stopped for 0.02 s inside it, and again after it, in the run.
python3 -I - "\$SALSA_E2E_FAILURES" "\$now" "\$dir" <<'PY'
import datetime as dt, json, os, sys
file, now, d = sys.argv[1], float(sys.argv[2]), sys.argv[3]
with open(file, "a") as f:
    f.write(json.dumps({"title": "the dialog keeps focus", "place": "tests/e2e/focus.spec.ts:12", "status": "failed",
                        "repeat": 1, "retry": 0, "start": now, "end": now + 0.1, "dir": d}) + "\n")
with open(os.path.join(os.path.dirname(file), "vm-pauses.log"), "a") as f:
    for at, s in ((now + 0.05, 0.02), (now + 0.15, 0.03)):
        f.write(f"{dt.datetime.fromtimestamp(at).astimezone().isoformat(timespec='milliseconds')} paused {s} s (real clock {s} s): the whole VM stopped, no other task ran\n")
# A cluster's front (global-setup.ts with SALSA_E2E_NODES): a connection to n2 inside the try, one to n3 after it.
with open(os.path.join(os.environ["SALSA_E2E_FRONT_LOGS"], "front-dev.jsonl"), "a") as f:
    for at, node in ((now + 0.05, "n2"), (now + 0.15, "n3")):
        f.write(json.dumps({"t": round(at, 3), "client": 40000, "node": node}) + "\n")
PY
sleep 0.2
echo '  1 failed'
exit 1
EOF2
chmod +x "$W/bin/npm"

RUNS=$W/runs
# e2e [ARGS…]: the wrapper as `just e2e ARGS` runs it, in mode $MODE. Sets rc, out, and dir (the run's directory).
e2e() {
  echo "$MODE" >"$W/mode"
  rm -f "$W/npm.txt"
  rc=0
  # The timeout: a run that waits on the pipe forever fails, as a killed suite's once did.
  out=$(PATH="$W/bin:$PATH" SALSA_E2E_RUNS="$RUNS" SALSA_E2E_RUNS_KEEP=${KEEP:-5} SALSA_E2E_RUNS_MB=${MB:-3000} \
    timeout -k 5 60 python3 -I "$real/tools/e2e-run/e2e-run" "$@" 2>&1) || rc=$?
  dir=$(sed -n '1s|^e2e-run: this run is kept in \(.*\)/ (.*|\1|p' <<<"$out")
  [[ -n $dir && -d $dir ]] || fail "its first line names no directory of its run: $out"
  [[ ${dir%/*} == "$RUNS" ]] || fail "its run is in $dir, not in $RUNS"
}
args() { sed -n 's/^arg=//p' "$W/npm.txt" | paste -sd' '; }

# A run that passes: its directory, named first and last, holds its output and the pauses' record.
MODE=pass e2e tests/e2e/a.spec.ts -g 'a name'
((rc == 0)) || fail "a passing run exited $rc: $out"
[[ $(args) == "--prefix web run e2e -- tests/e2e/a.spec.ts -g a name --output=$dir/test-results --reporter=list,$real/tools/e2e-run/reporter.mjs" ]] ||
  fail "the suite was run with: $(args)"
grep -qx "failures=$dir/failures.jsonl" "$W/npm.txt" || fail "the reporter was given no file in the run: $(cat "$W/npm.txt")"
[[ $(tail -n1 <<<"$out") == "e2e-run: passed; this run is kept in $dir/ (output.log, vm-pauses.log, test-results/)" ]] ||
  fail "a passing run's last line: $(tail -n1 <<<"$out")"
grep -q 'a server line on stderr' "$dir/output.log" && grep -q '1 passed' "$dir/output.log" ||
  fail "output.log doesn't hold the run's output and its servers' lines: $(cat "$dir/output.log")"
grep -q '1 passed' <<<"$out" || fail "the run's output wasn't shown as it ran: $out"
[[ -f $dir/vm-pauses.log && -f $dir/test-results/.last-run.json ]] || fail "the run's directory lacks its parts: $(find "$dir")"
python3 -I -c 'import fcntl, sys; fcntl.flock(open(sys.argv[1]), fcntl.LOCK_EX | fcntl.LOCK_NB)' "$dir/vm-pauses.log" ||
  fail "a recorder still holds the run's vm-pauses.log after it ended"
! grep -q 'the suite failed' <<<"$out" || fail "a passing run spoke of a failure: $out"

# A run that fails, then one that passes: the first one's trace and error context are where the
# second didn't touch them, and its lines named the try beside the pause inside it, not the one after.
MODE=fail e2e tests/e2e/focus.spec.ts
((rc == 1)) || fail "a failing run exited $rc, not 1: $out"
failed=$dir
try=$failed/test-results/focus-race-chromium-repeat1
grep -qxF "  the dialog keeps focus (tests/e2e/focus.spec.ts:12, repeat 1, failed): $try/ (error-context.md trace.zip)" <<<"$out" ||
  fail "the failure's lines don't name the try beside its directory: $out"
grep -A1 -F "  the dialog keeps focus (" <<<"$out" | grep -q '^    vm-pauses: 1 pause(s) while this ran' ||
  fail "the try's pauses aren't beside it, or aren't the one inside it: $out"
grep -A2 -F "  the dialog keeps focus (" <<<"$out" | grep -q 'paused 0.02 s' || fail "the try's pause isn't named: $out"
grep -q '^  the whole run: vm-pauses: 2 pause(s) while this ran' <<<"$out" || fail "the whole run's pauses aren't said: $out"
grep -A4 -F "  the dialog keeps focus (" <<<"$out" | grep -q "^    the dev server's front: the front's connections from .*: n2 took 1\$" ||
  fail "on a cluster, the try's lines don't name the node its front sent the try's connection to (and only that): $out"
[[ $(tail -n1 <<<"$out") == "e2e-run: failed (exit 1); this run is kept in $failed/ (output.log, vm-pauses.log, test-results/)" ]] ||
  fail "a failed run's last line: $(tail -n1 <<<"$out")"
grep -q 'the dialog keeps focus' "$failed/failures.jsonl" || fail "the failures' record isn't kept in the run"
MODE=pass e2e tests/e2e/focus.spec.ts
((rc == 0)) || fail "the second run exited $rc: $out"
[[ $dir != "$failed" ]] || fail "the second run used the first one's directory"
[[ -f $try/trace.zip && -f $try/error-context.md ]] || fail "the second run deleted the first one's trace: $(find "$RUNS")"

# --last-failed reads the newest run's record, not an empty outputDir.
MODE=pass e2e --last-failed
rm -f "$W/last-run-seen.json"
MODE=pass e2e --last-failed
grep -q '"status": "pass"' "$W/last-run-seen.json" || fail "--last-failed didn't get the last run's .last-run.json"

# A failure outside the tests says that no test failed, and the whole run's pauses.
MODE=setup e2e
((rc == 1)) || fail "a failed global setup exited $rc, not 1: $out"
grep -q '0 failed tries' <<<"$out" && grep -q 'no test failed: the failure was before or outside the tests' <<<"$out" ||
  fail "a failure outside the tests didn't say so: $out"
grep -q '^  the whole run: vm-pauses: no pause while this ran' <<<"$out" || fail "it didn't give the whole run's pauses: $out"
grep -q 'Error in global setup' "$dir/output.log" || fail "output.log lacks global setup's error"

# The caller's own --output and --reporter are kept as given, and not doubled.
MODE=pass e2e --output="$W/mine" --reporter=dot
[[ $(args) == "--prefix web run e2e -- --output=$W/mine --reporter=dot" ]] || fail "with the caller's own, the suite was run with: $(args)"
grep -qx 'failures=' "$W/npm.txt" || fail "with the caller's reporter, SALSA_E2E_FAILURES was set"
[[ $(tail -n1 <<<"$out") == "e2e-run: passed; this run is kept in $dir/ (output.log, vm-pauses.log)" ]] ||
  fail "with the caller's --output, the last line: $(tail -n1 <<<"$out")"

# Kept: the newest KEEP runs, the run itself always; then no more than MB, oldest first.
rm -rf "$RUNS"
for i in 1 2 3 4; do KEEP=3 MODE=pass e2e; done
[[ $(find "$RUNS" -mindepth 1 -maxdepth 1 | wc -l) == 3 ]] || fail "with KEEP=3, four runs left: $(command ls "$RUNS")"
grep -q 'removed 1 older run(s)' <<<"$out" || fail "it didn't say it removed a run: $out"
newest=$dir
KEEP=3 MB=0.001 MODE=big e2e
[[ $(command ls "$RUNS") == "${dir##*/}" ]] || fail "at most 1000 bytes, these runs were kept: $(command ls "$RUNS")"
big=$dir
KEEP=3 MB=0.001 MODE=pass e2e
[[ ! -e $big && ! -e $newest && -d $dir ]] || fail "the next run didn't remove the run over the size, or removed itself: $(command ls "$RUNS")"

# A SIGTERM to it ends the suite, and it still says where the run is.
echo sleep >"$W/mode"
rm -f "$W/npm.txt"
PATH="$W/bin:$PATH" SALSA_E2E_RUNS="$RUNS" python3 -I "$real/tools/e2e-run/e2e-run" >"$W/term.out" 2>&1 &
pid=$!
for _ in $(seq 100); do [[ -e $W/npm.txt ]] && break; sleep 0.05; done
[[ -e $W/npm.txt ]] || fail "the suite never started: $(cat "$W/term.out")"
kill -TERM "$pid"
rc=0
wait "$pid" || rc=$?
((rc != 0)) || fail "a stopped run exited 0: $(cat "$W/term.out")"
tail -n1 "$W/term.out" | grep -q "^e2e-run: failed (exit 143); this run is kept in $RUNS/" || fail "a stopped run's last line: $(cat "$W/term.out")"

# The suite SIGKILLed with its servers holding the pipe (an out-of-memory kill of Playwright's
# runner): it ends within seconds, not when the servers do, and nothing it started runs on.
# The pids of $W/left still running (not zombies), each with its command line.
left_running() {
  local p
  for p in $(cat "$W/left"); do
    alive "$p" && echo "$p $(tr '\0' ' ' <"/proc/$p/cmdline")"
  done
  true
}
: >"$W/left"
started=$(mono_ms)
MODE=killed e2e
took=$(mono_since "$started")
running=$(left_running)
[[ -z $running ]] || { kill -KILL $(cut -d' ' -f1 <<<"$running"); fail "a killed suite's servers run on: $running"; }
(($(wc -l <"$W/left") == 4)) || fail "the killed suite started $(wc -l <"$W/left") servers, not 4"
((took <= 10000)) || fail "a killed suite took $took ms to end, not 10 s or less: $out"
((rc == 137)) || fail "a killed suite exited $rc, not 137: $out"
grep -q "^e2e-run: the suite ended by SIGKILL (npm passes on its runner's): Playwright's runner was killed" <<<"$out" &&
  grep -q '^  no test failed before the suite was killed (SIGKILL, above)' <<<"$out" || fail "a killed suite's signal isn't said: $out"
grep -q '^e2e-run: ended [4-9] process(es) the suite left running' <<<"$out" && grep -q '^  [0-9]* sleep 302$' <<<"$out" ||
  fail "what the killed suite left isn't named: $out"
grep -q 'a server line after the runner died' "$dir/output.log" || fail "what came after the runner died wasn't kept: $(cat "$dir/output.log")"
! grep -q 'still held' <<<"$out" || fail "the pipe was still held after the suite's servers were ended: $out"
[[ $(tail -n1 <<<"$out") == "e2e-run: failed (exit 137); this run is kept in $dir/ (output.log, vm-pauses.log, test-results/)" ]] ||
  fail "a killed suite's last line: $(tail -n1 <<<"$out")"

# A passing run that leaves a process (not on its output): ended and named, the exit still 0; one
# that leaves none says nothing of it.
: >"$W/left"
MODE=leak e2e
[[ -z $(left_running) ]] || fail "a passing run's leftover runs on: $(left_running)"
((rc == 0)) || fail "a passing run with a leftover exited $rc: $out"
grep -q '^  [0-9]* sleep 304$' <<<"$out" || fail "a passing run's leftover isn't named: $out"
MODE=pass e2e
! grep -q 'the suite left running\|the suite ended by' <<<"$out" || fail "a passing run with nothing left spoke of it: $out"
echo ok
