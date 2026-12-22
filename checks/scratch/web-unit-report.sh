#!/usr/bin/env bash
# The web unit tests a check run runs once (gate 00's web-unit.sh, the setup step
# `00.web.unit.junit`), and what reads their report (require-web-tests.sh: `00.web.unit`, and every
# gate's `web.unit-required` through its own web-unit-required.sh), on a web/ of its own whose
# tests pass, are skipped or fail as this script says:
# - the step runs the suite once, as web/package.json's test script does, and leaves its report in
#   the run; a line that reads it runs no test;
# - a line still fails on a test that isn't there, was skipped or failed, and names it; a test
#   that fails is the report's, not the step's: `--all` (00.web.unit) fails and names it, and a
#   line that names only other tests passes;
# - a suite that doesn't run (no test found, a test script that isn't node's) fails the step,
#   loudly, and leaves no report, not an earlier one either;
# - a line's second try in a run, a line without the run's report, and a line run by hand run
#   the tests themselves, and say so when it's in a run;
# - gatelib.sh tells discover.py which lines read the report (the fourth column of
#   GATE_MODE=list), which is how each gets the step.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
real=${REPO_ROOT:?}
C0=$real/checks/00-walking-skeleton
W=$(mktemp -d "${GATE_TMP:?}/web-unit.XXXXXX")
mkdir -p "$W/root/web/src/net" "$W/root/web/app/src/net" "$W/run" "$W/tmp"
# The web/: each test file writes a line to $W/runs when node loads it (one line a run of the suite).
cat >"$W/root/web/package.json" <<'EOF'
{"scripts": {"test": "node --test \"src/**/*.test.mjs\" \"app/src/**/*.test.mjs\""}}
EOF
cat >"$W/root/web/src/net/pop.test.mjs" <<EOF
import { test } from 'node:test';
import { appendFileSync, existsSync } from 'node:fs';
appendFileSync('$W/runs', 'run\n');
test("the PoP input's thumbprint agrees", () => {});
test('a skipped one', { skip: true }, () => {});
test('one that fails on demand', () => { if (existsSync('$W/break')) throw new Error('broken on purpose'); });
EOF
cat >"$W/root/web/app/src/net/pop.test.mjs" <<'EOF'
import { test } from 'node:test';
test('the app has a pop of its own', () => {});
EOF
step() {
  rc=0
  REPO_ROOT=$W/root GATE_RUN_DIR=$W/run bash "$C0/web-unit.sh" >"$W/step.log" 2>&1 || rc=$?
}
# line [ARG…]: require-web-tests.sh as a gate's line runs it (GATE_NAME: the line's name). Sets rc.
line() {
  rc=0
  REPO_ROOT=$W/root GATE_RUN_DIR=$W/run GATE_TMP=$W/tmp GATE_ID=99 GATE_NAMES=${GATE_NAME:-a} \
    bash "$C0/require-web-tests.sh" "$@" >"$W/line.log" 2>&1 || rc=$?
}
runs() { wc -l <"$W/runs" 2>/dev/null || echo 0; }
next() { GATE_NAME=line$((++n)); }
n=0

# --- The step runs the suite once, and the lines read its report ------------------------------------------
step
((rc == 0)) || fail "the step exited $rc: $(cat "$W/step.log")"
[[ $(tail -n 1 "$W/step.log") == "ok: 4 web unit tests in 2 files ran (0 failed, 1 skipped)" ]] ||
  fail "the step's last word: $(cat "$W/step.log")"
[[ $(ls "$W/run") == web-unit && $(ls "$W/run/web-unit" | tr '\n' ' ') == "exit junit.xml output.txt " ]] ||
  fail "the step left in the run: $(ls -R "$W/run")"
(($(runs) == 1)) || fail "the step ran the suite $(runs) times"
grep -q "the PoP input's thumbprint agrees" "$W/run/web-unit/output.txt" || fail "output.txt isn't the spec reporter's"

next; line "pop.test.mjs: the PoP input's thumbprint agrees" "app/src/net/pop.test.mjs: the app has a pop of its own"
((rc == 0)) || fail "a line whose tests are all there exited $rc: $(cat "$W/line.log")"
[[ $(cat "$W/line.log") == "ok: 2 required web unit tests ran and passed" ]] || fail "the line's word: $(cat "$W/line.log")"
next; line "pop.test.mjs: no such test" "app/src/net/pop.test.mjs: the PoP input's thumbprint agrees" "pop.test.mjs: a skipped one"
((rc == 1)) || fail "a line with a missing, a misplaced and a skipped test exited $rc, want 1"
[[ $(cat "$W/line.log") == "FAIL: no test 'no such test' in web/**/pop.test.mjs; no test 'the PoP input's thumbprint agrees' in web/app/src/net/pop.test.mjs; 'a skipped one' in pop.test.mjs was skipped" ]] ||
  fail "the problems aren't named: $(cat "$W/line.log")"
next; line --all
((rc == 0)) || fail "--all on a suite that passed exited $rc: $(cat "$W/line.log")"
grep -q "the PoP input's thumbprint agrees" "$W/line.log" || fail "--all doesn't print the suite's output"
[[ $(tail -n 1 "$W/line.log") == "ok: 4 web unit tests ran, and none failed" ]] || fail "--all's last word: $(tail -n 1 "$W/line.log")"
for bad in "" "pop.test.mjs" "--all pop.test.mjs: x" ": a name"; do
  next
  # shellcheck disable=SC2086 # the words are the arguments
  line $bad
  ((rc == 2)) || fail "require-web-tests.sh '$bad' exited $rc, want a usage error (2)"
done
(($(runs) == 1)) || fail "a line that had the run's report ran the suite"

# --- A test that fails is the report's, and the lines that name it fail -----------------------------------
touch "$W/break"
step
((rc == 0)) || fail "the step failed on a test that failed (the lines say so): $(cat "$W/step.log")"
grep -q "1 failed, 1 skipped); node --test exited 1" "$W/step.log" || fail "the step doesn't say a test failed: $(cat "$W/step.log")"
next; line --all
((rc == 1)) || fail "--all on a suite with a failure exited $rc, want 1"
[[ $(tail -n 1 "$W/line.log") == "FAIL: node --test exited 1: 'one that fails on demand' in src/net/pop.test.mjs failed" ]] ||
  fail "--all doesn't name the failed test: $(tail -n 1 "$W/line.log")"
grep -q "broken on purpose" "$W/line.log" || fail "--all doesn't print the failure's output"
next; line "pop.test.mjs: one that fails on demand"
[[ $rc == 1 && $(cat "$W/line.log") == "FAIL: 'one that fails on demand' in pop.test.mjs failed" ]] ||
  fail "a line naming the failed test: exit $rc, $(cat "$W/line.log")"
next; line "pop.test.mjs: the PoP input's thumbprint agrees"
((rc == 0)) || fail "a line naming only tests that passed failed beside another's failure: $(cat "$W/line.log")"
((($(runs)) == 2)) || fail "the lines ran the suite: $(runs) runs, want the step's 2"

# --- A line's second try runs the tests itself: a test that fails only sometimes is flaky, not failed -----
rm "$W/break"
line "pop.test.mjs: one that fails on demand"  # the same line ($GATE_NAME) as the one above that failed
((rc == 0)) || fail "a line's second try read the report again rather than running the tests: $(cat "$W/line.log")"
grep -q "its second try): running them here" "$W/line.log" || fail "a second try doesn't say it runs the tests: $(cat "$W/line.log")"
((($(runs)) == 3)) || fail "a second try didn't run the suite once"
[[ $(ls "$W/tmp") ]] || fail "the second try's run of the tests isn't in the line's scratch"

# --- A suite that doesn't run fails the step and leaves no report -----------------------------------------
cp "$W/root/web/package.json" "$W/package.json"
echo '{"scripts": {"test": "node --test \"nothing/**/*.test.mjs\""}}' >"$W/root/web/package.json"
step
((rc == 1)) || fail "the step passed though node found no test (node exits 0 then)"
[[ $(tail -n 1 "$W/step.log") == "FAIL: the web unit tests didn't run (node --test exited 0)" ]] ||
  fail "the step's last word on no tests: $(cat "$W/step.log")"
[[ -z $(ls "$W/run") ]] || fail "a step that failed left in the run: $(ls -R "$W/run")"
next; line "pop.test.mjs: the PoP input's thumbprint agrees"
((rc == 1)) || fail "a line with no report and a suite that doesn't run exited $rc, want 1"
grep -q "(the line doesn't have the step 00.web.unit.junit): running the web unit tests here" "$W/line.log" ||
  fail "a line without the run's report doesn't say so: $(cat "$W/line.log")"
grep -q "FAIL: the web unit tests didn't run" "$W/line.log" || fail "the line doesn't say the suite didn't run: $(cat "$W/line.log")"
echo '{"scripts": {"test": "vitest run"}}' >"$W/root/web/package.json"
step
[[ $rc == 1 && $(tail -n 1 "$W/step.log") == "FAIL: web/package.json's test script isn't \`node --test …\`: vitest run" ]] ||
  fail "a test script that isn't node's: exit $rc, $(cat "$W/step.log")"
mv "$W/package.json" "$W/root/web/package.json"

# --- Without a run's report, a line runs the tests itself -------------------------------------------------
before=$(runs)
next; line "pop.test.mjs: the PoP input's thumbprint agrees"
((rc == 0 && $(runs) == before + 1)) || fail "a line with no report in the run: exit $rc, $(cat "$W/line.log")"
rc=0
(cd "$W" && env -u GATE_RUN_DIR -u GATE_TMP REPO_ROOT="$W/root" TMPDIR="$W/tmp" \
  bash "$C0/require-web-tests.sh" "pop.test.mjs: no such test") >"$W/hand.log" 2>&1 || rc=$?
[[ $rc == 1 && $(cat "$W/hand.log") == "FAIL: no test 'no such test' in web/**/pop.test.mjs" ]] ||
  fail "by hand, outside a run: exit $rc, $(cat "$W/hand.log")"
step
((rc == 0)) || fail "the step, run again, exited $rc: $(cat "$W/step.log")"
before=$(runs)
next; line "pop.test.mjs: the PoP input's thumbprint agrees"
((rc == 0 && $(runs) == before)) || fail "after the step ran again, a line exited $rc or ran the tests"

# --- Which lines read the report --------------------------------------------------------------------------
mkdir -p "$W/gate"
cat >"$W/gate/gate.sh" <<'EOF'
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
check web.unit-required -- bash "$C/web-unit-required.sh"
check web.unit.required --timeout 60 -- bash "$C0/require-web-tests.sh" "a.test.ts: a test"
check both -- bash "$C0/require-rust-tests.sh" a_test "$C0/require-web-tests.sh"
check plain -- bash -c 'echo web-unit-required.sh is only named here'
check tests.required -- bash "$C0/require-rust-tests.sh" a_test
EOF
listed=$(REPO_ROOT=$real GATE_MODE=list GATE_ID=list GATE_RESULTS=/dev/null GATE_DIR=$W/gate \
  GATE_LOGDIR=/dev/null GATE_TMP=/dev/null GATE_RUN_DIR=/dev/null GATE_STAGE=any bash "$W/gate/gate.sh")
want=$(printf 'check\tweb.unit-required\t900\tweb-unit\ncheck\tweb.unit.required\t60\tweb-unit\ncheck\tboth\t900\ttests-list,web-unit\ncheck\tplain\t900\t\ncheck\ttests.required\t900\ttests-list')
[[ $listed == "$want" ]] || fail "gatelib.sh lists the lines as: $(printf '%s' "$listed" | cat -A)"
echo ok
