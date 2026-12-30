#!/usr/bin/env bash
# What the e2e check (tools/checks/e2e.sh) runs, on a made-up checkout, with an `npm` that writes
# down what it was given and a discover.py that answers as the real one does:
# - the suite with the checkout's release build, which 00.build.release made for this run, whatever
#   the caller's environment names, and nothing when that build isn't there. global-setup.ts takes
#   target/debug/ when the two variables are unset, and no check builds that;
# - as `e2e`, the whole suite, each test three times, whatever the scope and the change; on six
#   workers (it is `alone`), in every scope;
# - as `e2e.changed` (what a change waits for), the spec files the change adds or edits, and the
#   test of another spec file that pins what it changes (e2e_pins.py, whose rules
#   test_e2e_pins.py holds), each test once; nothing when it touches none and changes no pin; and a
#   failure, not less, when there is no main to read the change against;
# - each try's Playwright output in a directory of its own in the run, <run>/tmp/e2e/try-N/: a
#   failed check may be run again in the same run, and Playwright empties its output directory as
#   it starts, so with one directory the rerun would delete the first failure's error-context.md
#   and trace.
#   A failed try's log names that directory and its failed tests; a passing try leaves nothing.
#   The rerun runs only the spec files whose tests failed in the try before it (by its Playwright
#   output, kept as try-N.log), the same number of times; all of it again when that output can't
#   say every failed test; and a try of the other check (e2e.changed's, before e2e's) narrows nothing.
# - as `e2e` for a fix (GATE_SCOPE=merge), given main's failed log (GATE_MAIN_LOG), the spec files
#   that failed there, three times; the whole suite when that log can't say every failed test.
# - the host's pauses recorded while the suite runs, in the run's logs/vm-pauses.log, and a failed
#   try's log saying whether one overlapped it (tools/vm-pauses);
# - a failed try's log naming the tests whose Playwright worker was SIGKILLed (the machine
#   ran short of memory), which the runner reports as no more than an unexpected exit;
# - a try's end when npm's ends (tools/e2e-run/watch.py): Playwright's runner SIGKILLed with
#   servers still holding its output, ended within seconds, failed, the servers ended and named.
#   Behind `| tee` it waited for them until the check's timeout.
set -euo pipefail
source "${REPO_ROOT:?}/checks/00-walking-skeleton/lib.sh" # fail, mono_ms, mono_since
real=$REPO_ROOT
W=$(mktemp -d "${GATE_TMP:?}/e2e-check.XXXXXX")
mkdir -p "$W/root/target/release" "$W/root/target/debug" "$W/root/tools/checks" "$W/root/web" "$W/bin"
# The checkout, a git repository on main: its spec files, of which app-home.spec.ts pins
# the keys of an API answer in its second test, and the API's description of that answer.
mkdir -p "$W/root/web/tests/e2e" "$W/root/web/src" "$W/root/api"
touch "$W/root/web/tests/e2e/"{desktop,terminal,focus}.spec.ts "$W/root/web/tests/e2e/helpers.ts" "$W/root/web/src/app.ts"
cat >"$W/root/web/tests/e2e/app-home.spec.ts" <<'EOF2'
test('home lists the targets', async () => {});

test('each target is a name and a kind', async ({ request }) => {
  const item = await (await request.get('/api/v1/targets')).json();
  expect(Object.keys(item).sort()).toEqual(['kind', 'name']);
});

test('an H.264 desktop plays', async () => {
  await desktopFor(env('SALSA_E2E_VIDEO_STATE'));
});
EOF2
printf '{"required": ["name", "kind"]}\n' >"$W/root/api/openapi.json"
G=(git -C "$W/root" -c user.name=t -c user.email=t@t)
"${G[@]}" init -q -b main
"${G[@]}" add web api
"${G[@]}" commit -q -m base
"${G[@]}" checkout -q -b item
# The paths of a change: two spec files it edits, one it deleted, a helper beside them, and code.
echo "// edited" | tee -a "$W/root/web/tests/e2e/"{terminal,desktop}.spec.ts "$W/root/web/src/app.ts" >/dev/null
printf '%s\n' web/src/app.ts web/tests/e2e/terminal.spec.ts web/tests/e2e/gone.spec.ts web/tests/e2e/helpers.ts \
  web/tests/e2e/desktop.spec.ts docs/a.md >"$W/changed.txt"
printf '%s\n' web/src/app.ts docs/a.md >"$W/changed-no-spec.txt"
# The npm writes down what it was given. With $W/fail there, it fails as Playwright does: it
# empties the output directory it was given and leaves a failed test's files in it.
cat >"$W/bin/npm" <<EOF2
#!/usr/bin/env bash
{
  echo "SALSA_BIN=\${SALSA_BIN:-}"
  echo "SALSA_DEV_BIN=\${SALSA_DEV_BIN:-}"
  echo "args=\$*"
} >"$W/npm.txt"
{
  echo "SALSA_H264_BIN=\${SALSA_H264_BIN:-}"
  echo "SALSA_H264_DEV_BIN=\${SALSA_H264_DEV_BIN:-}"
} >"$W/npm-h264.txt"
out=
for arg; do [[ \$arg == --output=* ]] && out=\${arg#--output=}; done
[[ -n \$out ]] || exit 0
rm -rf "\$out" && mkdir -p "\$out"
echo '{"status": "passed"}' >"\$out/.last-run.json"
[[ -e $W/fail ]] || exit 0
summary=\$(cat "$W/fail")
rm "$W/fail"
[[ -z \$summary ]] || printf '%s\\n' "\$summary"
mkdir "\$out/focus-race-chromium-repeat1" "\$out/passing-with-files-chromium"
echo shot >"\$out/passing-with-files-chromium/shot.png"
printf '# Test info\\n\\n- Name: focus.spec.ts >> the dialog keeps focus\\n' >"\$out/focus-race-chromium-repeat1/error-context.md"
echo trace >"\$out/focus-race-chromium-repeat1/trace.zip"
exit 1
EOF2
chmod +x "$W/bin/npm"

# suite [NAME=VALUE…]: e2e.sh as `just gate` runs the `e2e` check in a run of every check, or with these
# variables instead, in the run $RUN. `MODE=changed suite …` is the `e2e.changed` check. Sets rc
# and out.
RUN=$W/run
MODE=
suite() {
  rm -f "$W/npm.txt"
  mkdir -p "$RUN"
  rc=0
  out=$(env -u SALSA_BIN -u SALSA_DEV_BIN -u GATE_AREAS -u GATE_RUN_LOGS -u GATE_CHECK -u GATE_MAIN_LOG PATH="$W/bin:$PATH" GATE_ROOT="$W/root" GATE_RUN_DIR="$RUN" \
    GATE_SCOPE=main GATE_CHANGED="$W/changed.txt" "$@" bash "$real/tools/checks/e2e.sh" $MODE 2>&1) || rc=$?
}

# No release build: it fails, names what is missing, and the suite never starts.
suite
((rc == 1)) || fail "with no release build it exited $rc, not 1: $out"
grep -q "target/release/salsa is missing: 00.build.release builds it" <<<"$out" || fail "it didn't name the missing build: $out"
[[ ! -e $W/npm.txt ]] || fail "it ran the suite with no release build"

# Half of it (salsa alone) is still not a build.
printf '#!/bin/sh\n' >"$W/root/target/release/salsa"
chmod +x "$W/root/target/release/salsa"
suite
((rc == 1)) || fail "with no release salsa-dev it exited $rc, not 1: $out"
grep -q "target/release/salsa-dev is missing" <<<"$out" || fail "it didn't name the missing salsa-dev: $out"
[[ ! -e $W/npm.txt ]] || fail "it ran the suite with no release salsa-dev"

# The whole suite's `video` server is a build with Salsa's own H.264 (a cargo feature the build
# that ships doesn't have), which gate 36's step makes in target/h264: without it, it fails,
# names what is missing, and the suite never starts.
cp "$W/root/target/release/salsa" "$W/root/target/release/salsa-dev"
suite
((rc == 1)) || fail "with no build with H.264 it exited $rc, not 1: $out"
grep -q "target/h264/release/salsa is missing: 36.build.h264 builds it" <<<"$out" || fail "it didn't name the missing H.264 build: $out"
[[ ! -e $W/npm.txt ]] || fail "it ran the suite with no build with H.264"
mkdir -p "$W/root/target/h264/release"
cp "$W/root/target/release/salsa" "$W/root/target/h264/release/salsa"
cp "$W/root/target/release/salsa" "$W/root/target/h264/release/salsa-dev"

# With the builds: the suite gets its two binaries, and the two with H.264.
want="SALSA_BIN=$W/root/target/release/salsa
SALSA_DEV_BIN=$W/root/target/release/salsa-dev
args=--prefix web run e2e -- --repeat-each=3 --retries=0 --forbid-only --workers=6 --output=$RUN/tmp/e2e/try-1"
suite
((rc == 0)) || fail "with the release build it exited $rc: $out"
[[ $(cat "$W/npm.txt") == "$want" ]] || fail "the suite was run with: $(cat "$W/npm.txt")"
[[ $(cat "$W/npm-h264.txt") == "SALSA_H264_BIN=$W/root/target/h264/release/salsa
SALSA_H264_DEV_BIN=$W/root/target/h264/release/salsa-dev" ]] || fail "the suite's H.264 build was: $(cat "$W/npm-h264.txt")"

# A debug build beside it, named by the caller's environment, changes nothing.
cp "$W/root/target/release/salsa" "$W/root/target/debug/salsa"
cp "$W/root/target/release/salsa" "$W/root/target/debug/salsa-dev"
suite SALSA_BIN="$W/root/target/debug/salsa" SALSA_DEV_BIN="$W/root/target/debug/salsa-dev"
((rc == 0)) || fail "with both builds it exited $rc: $out"
[[ $(cat "$W/npm.txt") == "$want" ]] || fail "with a debug build named, the suite was run with: $(cat "$W/npm.txt")"

# `e2e` is the whole suite three times whatever it is run for: a fix for a failure on main, which
# must pass it on its own code, runs it before it merges, with a change of its own. There
# it is `alone` as in a run of every check, and has six workers too: on three the
# whole suite outgrew its 2400 s timeout that way (2026-12-20).
suite GATE_SCOPE=merge GATE_AREAS="* core desktop"
((rc == 0)) || fail "before a merge it exited $rc: $out"
[[ $(cat "$W/npm.txt") == "$want" ]] || fail "before a merge, the whole suite was run with: $(cat "$W/npm.txt")"
suite GATE_SCOPE=only
((rc == 0)) || fail "run by --only it exited $rc: $out"
[[ $(cat "$W/npm.txt") == "$want" ]] || fail "run by --only, the whole suite was run with: $(cat "$W/npm.txt")"

# `e2e.changed`, what a change waits for: the spec files the change adds or edits, in the
# change's order, each test once. Not the one it deleted, the helper, or the code.
MODE=changed
once="--repeat-each=1 --retries=0 --forbid-only --workers=3 --output=$RUN/tmp/e2e/try-1"
suite GATE_SCOPE=merge GATE_AREAS="desktop terminal"
((rc == 0)) || fail "for a change to two spec files it exited $rc: $out"
grep -qx "args=--prefix web run e2e -- tests/e2e/terminal.spec.ts tests/e2e/desktop.spec.ts $once" "$W/npm.txt" ||
  fail "for a change to two spec files, the suite was run with: $(cat "$W/npm.txt")"
# Neither is on the `video` server: no build with H.264 is made or named for them.
[[ $(cat "$W/npm-h264.txt") == "SALSA_H264_BIN=
SALSA_H264_DEV_BIN=" ]] || fail "for a change to two spec files off the video server, the H.264 build was: $(cat "$W/npm-h264.txt")"

# A change that touches no spec file, and nothing a spec pins: nothing to run, and it says so.
suite GATE_SCOPE=merge GATE_CHANGED="$W/changed-no-spec.txt"
((rc == 0)) || fail "for a change to no spec file it exited $rc: $out"
grep -q "this change adds or edits no spec file, and no other spec's test pins what it changes" <<<"$out" ||
  fail "it didn't say that nothing ran: $out"
[[ ! -e $W/npm.txt ]] || fail "for a change to no spec file it ran: $(cat "$W/npm.txt")"

# A change to the answer's keys (committed: the diff is against the merge base with main) runs
# the one test that pins them, at its line, after the spec files the change edits; and the log
# says why.
printf '{"required": ["name", "kind", "host"]}\n' >"$W/root/api/openapi.json"
"${G[@]}" commit -q -am host
printf '%s\n' api/openapi.json web/tests/e2e/terminal.spec.ts >"$W/changed-pin.txt"
suite GATE_SCOPE=merge GATE_CHANGED="$W/changed-pin.txt"
((rc == 0)) || fail "for a change a spec pins it exited $rc: $out"
grep -qx "args=--prefix web run e2e -- tests/e2e/terminal.spec.ts tests/e2e/app-home.spec.ts:3 $once" "$W/npm.txt" ||
  fail "for a change a spec pins, the suite was run with: $(cat "$W/npm.txt")"
grep -qF "lists: web/tests/e2e/app-home.spec.ts:5 pins a list api/openapi.json changes (host)" <<<"$out" ||
  fail "the log didn't say which list pins the change: $out"
grep -qF "e2e.changed: 1 spec file(s) the change adds or edits, 1 test(s) or file(s) that pin what it changes" <<<"$out" ||
  fail "the log didn't count what it runs: $out"

# Salsa's own H.264 is built (by cargo, here one that only says it ran) for a picked test that is on
# the `video` server, and not for another test of its file, as the pick above was.
[[ $(cat "$W/npm-h264.txt") == "SALSA_H264_BIN=
SALSA_H264_DEV_BIN=" ]] || fail "for a picked test off the video server, the H.264 build was: $(cat "$W/npm-h264.txt")"
printf '#!/bin/sh\necho "$*" >"%s"\n' "$W/cargo.txt" >"$W/bin/cargo"
chmod +x "$W/bin/cargo"
home=$W/root/web/tests/e2e/app-home.spec.ts
sed -i.off "4s/^/  await desktopFor(env('SALSA_E2E_VIDEO_STATE'));/" "$home"
suite GATE_SCOPE=merge GATE_CHANGED="$W/changed-pin.txt"
((rc == 0)) || fail "for a picked test on the video server it exited $rc: $out"
grep -qx "args=--prefix web run e2e -- tests/e2e/terminal.spec.ts tests/e2e/app-home.spec.ts:3 $once" "$W/npm.txt" ||
  fail "for a picked test on the video server, the suite was run with: $(cat "$W/npm.txt")"
grep -q -- "--target-dir target/h264" "$W/cargo.txt" 2>/dev/null || fail "for a picked test on the video server no H.264 build was made: $out"
grep -qxF "e2e.changed: Salsa's own H.264 is built, for tests/e2e/app-home.spec.ts:3" <<<"$out" ||
  fail "the log didn't say what the H.264 build is for: $out"
[[ $(cat "$W/npm-h264.txt") == "SALSA_H264_BIN=$W/root/target/h264/release/salsa
SALSA_H264_DEV_BIN=$W/root/target/h264/release/salsa-dev" ]] || fail "for a picked test on the video server, the H.264 build was: $(cat "$W/npm-h264.txt")"
mv "$home.off" "$home"
rm "$W/bin/cargo" "$W/cargo.txt"

# Without a main to read the change against, it fails, and says so: it doesn't run less.
"${G[@]}" branch -q -m main old-main
suite GATE_SCOPE=merge GATE_CHANGED="$W/changed-pin.txt"
((rc == 1)) || fail "with no main it exited $rc, not 1: $out"
grep -qF "no merge base of main and HEAD" <<<"$out" || fail "with no main it didn't say why it failed: $out"
[[ ! -e $W/npm.txt ]] || fail "with no main it ran: $(cat "$W/npm.txt")"
"${G[@]}" branch -q -m old-main main
MODE=

# None of the tries above failed, and none left anything in the run.
[[ ! -e $RUN/tmp/e2e ]] || fail "passing tries left $(find "$RUN/tmp/e2e")"

# A try that fails, and a rerun of it in the same run, which passes: two tries, two
# directories, and the first one's files are still there after the second.
RUN=$W/run-rerun
FAILED='  1 failed
    [chromium] › tests/e2e/focus.spec.ts:3:1 › the dialog keeps focus
  1 error was not a part of any test, see above for details
  4 passed (1.0s)'
FOCUS='  1 failed
    [chromium] › tests/e2e/focus.spec.ts:3:1 › the dialog keeps focus
  4 passed (1.0s)'
echo "$FOCUS" >"$W/fail"
suite
((rc == 1)) || fail "the failing try exited $rc, not 1: $out"
first=$RUN/tmp/e2e/try-1/focus-race-chromium-repeat1
grep -q -- "--output=$RUN/tmp/e2e/try-1\$" "$W/npm.txt" || fail "the first try was run with: $(cat "$W/npm.txt")"
grep -qF "try 1 failed (exit 1). Its tests' output is kept in $RUN/tmp/e2e/try-1" <<<"$out" ||
  fail "the failed try's log didn't name where its output is: $out"
grep -qxF "  focus.spec.ts >> the dialog keeps focus: $first/ (error-context.md trace.zip)" <<<"$out" ||
  fail "the failed try's log didn't name the failed test beside its directory: $out"
! grep -q "passing-with-files" <<<"$out" || fail "the failed try's log listed a test that passed: $out"
! grep -q "lost their Playwright worker" <<<"$out" || fail "a test that failed of its own was blamed on a killed worker: $out"
[[ -f $RUN/logs/vm-pauses.log ]] || fail "the run has no logs/vm-pauses.log: $(find "$RUN")"
grep -Fq "== vm-pauses: no pause while this ran (" <<<"$out" || fail "the failed try's log doesn't say whether a pause overlapped it: $out"
! grep -q Terminated <<<"$out" || fail "stopping the recorder printed to the log: $out"
python3 -I -c 'import fcntl, sys; fcntl.flock(open(sys.argv[1]), fcntl.LOCK_EX | fcntl.LOCK_NB)' "$RUN/logs/vm-pauses.log" ||
  fail "a recorder still holds the run's vm-pauses.log after the try ended"
suite
((rc == 0)) || fail "the rerun exited $rc: $out"
grep -qx -- "args=--prefix web run e2e -- tests/e2e/focus.spec.ts --repeat-each=3 --retries=0 --forbid-only --workers=6 --output=$RUN/tmp/e2e/try-2" "$W/npm.txt" ||
  fail "the rerun wasn't of the failed spec file alone, three times: $(cat "$W/npm.txt")"
grep -qF "e2e: try 2 runs again only the 1 spec file(s) whose tests failed in try 1: focus.spec.ts" <<<"$out" ||
  fail "the rerun didn't say it runs the failed spec file alone: $out"
[[ -f $first/error-context.md && -f $first/trace.zip ]] || fail "the rerun deleted the first try's files: $(find "$RUN")"
[[ ! -e $RUN/tmp/e2e/try-2 && ! -e $RUN/tmp/e2e/try-2.log ]] || fail "the passing rerun left $(find "$RUN/tmp/e2e")"

# A failed try whose output can't say every failed test (an error outside the tests): the rerun
# runs all of it again.
RUN=$W/run-outside
echo "$FAILED" >"$W/fail"
suite
((rc == 1)) || fail "the failing try exited $rc, not 1: $out"
suite
grep -qx -- "args=--prefix web run e2e -- --repeat-each=3 --retries=0 --forbid-only --workers=6 --output=$RUN/tmp/e2e/try-2" "$W/npm.txt" ||
  fail "after an error outside the tests, the rerun wasn't the whole suite: $(cat "$W/npm.txt")"
grep -qF "e2e: try 1's output can't say every test that failed in it: try 2 runs all it ran again" <<<"$out" ||
  fail "the rerun didn't say why it runs everything: $out"

# A test whose worker was SIGKILLed (out of memory): the runner says only that the
# worker exited, and the log names the kill.
RUN=$W/run-worker
printf '%s\n' '  1) [chromium] › tests/e2e/focus.spec.ts:3:1 › the dialog keeps focus' '' \
  '    Error: worker process exited unexpectedly (code=null, signal=SIGKILL)' '' "$FOCUS" >"$W/fail"
suite
((rc == 1)) || fail "the try with a killed worker exited $rc, not 1: $out"
grep -qF "  1 test(s) lost their Playwright worker to a SIGKILL: the machine ran short of memory (the kernel's or systemd's out-of-memory kill), not the test" <<<"$out" ||
  fail "the try with a killed worker didn't name the kill: $out"

# e2e.changed's failed try, then e2e's first try in the same run (a fix runs both):
# e2e's is the whole suite, not what e2e.changed failed. Then e2e.changed's rerun is its own.
RUN=$W/run-both
echo "$FOCUS" >"$W/fail"
MODE=changed suite GATE_SCOPE=merge GATE_CHANGED="$W/changed-pin.txt" GATE_CHECK=e2e.changed
((rc == 1)) || fail "e2e.changed's failing try exited $rc, not 1: $out"
suite GATE_SCOPE=merge GATE_CHECK=e2e
grep -qx -- "args=--prefix web run e2e -- --repeat-each=3 --retries=0 --forbid-only --workers=6 --output=$RUN/tmp/e2e/try-2" "$W/npm.txt" ||
  fail "e2e after e2e.changed's failed try wasn't the whole suite: $(cat "$W/npm.txt")"
# (e2e's passing try left nothing, so this is try 2 again.)
MODE=changed suite GATE_SCOPE=merge GATE_CHANGED="$W/changed-pin.txt" GATE_CHECK=e2e.changed
grep -qx -- "args=--prefix web run e2e -- tests/e2e/focus.spec.ts --repeat-each=1 --retries=0 --forbid-only --workers=3 --output=$RUN/tmp/e2e/try-2" "$W/npm.txt" ||
  fail "e2e.changed's rerun wasn't of its failed spec file, once: $(cat "$W/npm.txt")"

# e2e.changed ran one test of a file (FILE:LINE) and it failed: the rerun is that test, not the
# file's others, which the first try never ran.
RUN=$W/run-one-test
printf '%s\n' '  1 failed' '    [chromium] › tests/e2e/app-home.spec.ts:3:1 › each target is a name and a kind' \
  '  1 passed (1.0s)' >"$W/fail"
MODE=changed suite GATE_SCOPE=merge GATE_CHANGED="$W/changed-pin.txt" GATE_CHECK=e2e.changed
((rc == 1)) || fail "e2e.changed's failing try exited $rc, not 1: $out"
MODE=changed suite GATE_SCOPE=merge GATE_CHANGED="$W/changed-pin.txt" GATE_CHECK=e2e.changed
grep -qx -- "args=--prefix web run e2e -- tests/e2e/app-home.spec.ts:3 --repeat-each=1 --retries=0 --forbid-only --workers=3 --output=$RUN/tmp/e2e/try-2" "$W/npm.txt" ||
  fail "e2e.changed's rerun of one failed test wasn't that test alone: $(cat "$W/npm.txt")"

# A fix given main's failed log: those spec files, three times; one that the
# fix deleted is left out. A log that can't say every failed test: the whole suite.
RUN=$W/run-fix
printf '%s\n' '  2 failed' '    [chromium] › tests/e2e/focus.spec.ts:3:1 › the dialog keeps focus' \
  '    [chromium] › tests/e2e/gone.spec.ts:3:1 › a test of a file since deleted' '  4 passed (1.0s)' >"$W/main.log"
suite GATE_SCOPE=merge GATE_CHECK=e2e GATE_MAIN_LOG="$W/main.log"
((rc == 0)) || fail "a fix exited $rc: $out"
grep -qx -- "args=--prefix web run e2e -- tests/e2e/focus.spec.ts --repeat-each=3 --retries=0 --forbid-only --workers=6 --output=$RUN/tmp/e2e/try-1" "$W/npm.txt" ||
  fail "a fix wasn't main's failed spec file, three times: $(cat "$W/npm.txt")"
grep -qF "e2e: a fix: the 1 spec file(s) whose tests failed on main ($W/main.log)" <<<"$out" ||
  fail "a fix didn't say what it runs: $out"
echo "$FAILED" >"$W/main.log"
suite GATE_SCOPE=merge GATE_CHECK=e2e GATE_MAIN_LOG="$W/main.log"
grep -qx -- "args=--prefix web run e2e -- --repeat-each=3 --retries=0 --forbid-only --workers=6 --output=$RUN/tmp/e2e/try-1" "$W/npm.txt" ||
  fail "with a log of main's that can't say every failure, a fix ran: $(cat "$W/npm.txt")"
# In a run of every check the log is never read: the whole suite.
echo "$FOCUS" >"$W/main.log"
RUN=$W/run-main-log
suite GATE_SCOPE=main GATE_CHECK=e2e GATE_MAIN_LOG="$W/main.log"
grep -qx -- "args=--prefix web run e2e -- --repeat-each=3 --retries=0 --forbid-only --workers=6 --output=$RUN/tmp/e2e/try-1" "$W/npm.txt" ||
  fail "in a run of every check, given a log, the suite was run with: $(cat "$W/npm.txt")"

# A try that fails before any test (global setup, say) says so, and the next one is still try 2.
RUN=$W/run-setup
mkdir -p "$RUN/tmp/e2e/try-1"
suite
grep -q -- "--output=$RUN/tmp/e2e/try-2\$" "$W/npm.txt" || fail "after a try-1, the next try was run with: $(cat "$W/npm.txt")"
cat >"$W/bin/npm" <<'EOF2'
#!/usr/bin/env bash
echo "Error in global setup" >&2
exit 1
EOF2
RUN=$W/run-setup2
suite
((rc == 1)) || fail "a failed global setup exited $rc, not 1: $out"
grep -q "no test left output" <<<"$out" || fail "a failure outside the tests didn't say nothing was kept: $out"

# Playwright's runner SIGKILLed (out of memory) with global setup's servers holding its
# output: one a child, one in a session of its own, one deaf to SIGTERM. The try ends when npm
# does, failed, within seconds, its log as Playwright left it, the servers ended and named, and
# the rerun runs everything again (the log can't say what failed). Behind `| tee` it waited for
# the servers until the check's timeout (2400 s for `e2e`). The timeout here fails such a wait.
cat >"$W/bin/npm" <<EOF2
#!/usr/bin/env bash
sleep 300 & echo \$! >>"$W/left"
setsid bash -c 'echo \$\$ >>"\$1"; exec sleep 301' - "$W/left" &
bash -c 'trap "" TERM; echo \$\$ >>"\$1"; sleep 302' - "$W/left" &
echo 'Running 3 tests using 1 worker'
sleep 0.3
kill -KILL \$\$
EOF2
: >"$W/left"
RUN=$W/run-killed
mkdir -p "$RUN"
start=$(mono_ms)
rc=0
out=$(env -u SALSA_BIN -u SALSA_DEV_BIN -u GATE_AREAS -u GATE_RUN_LOGS -u GATE_CHECK -u GATE_MAIN_LOG PATH="$W/bin:$PATH" \
  GATE_ROOT="$W/root" GATE_RUN_DIR="$RUN" GATE_SCOPE=main timeout -k 5 60 bash "$real/tools/checks/e2e.sh" 2>&1) || rc=$?
took=$(mono_since "$start")
running=$(while read -r pid; do if kill -0 "$pid" 2>/dev/null; then echo "$pid"; fi; done <"$W/left")
[[ -z $running ]] || { kill -KILL $running; fail "a killed try's servers run on: $running"; }
(($(wc -l <"$W/left") == 3)) || fail "the killed try started $(wc -l <"$W/left") servers, not 3"
((took <= 10000)) || fail "a try whose runner was killed took $took ms to end, not 10 s or less (exit $rc): $out"
((rc == 137)) || fail "a try whose runner was killed exited $rc, not 137 (npm's SIGKILL): $out"
grep -q "^e2e: the suite ended by SIGKILL (npm passes on its runner's)" <<<"$out" ||
  fail "a killed try didn't say its signal: $out"
grep -q '^e2e: ended [3-9] process(es) the suite left running' <<<"$out" && grep -q '^  [0-9]* sleep 301$' <<<"$out" ||
  fail "what the killed try left isn't named: $out"
grep -q "== e2e: try 1 failed (exit 137)" <<<"$out" || fail "a killed try's failure isn't said: $out"
[[ $(cat "$RUN/tmp/e2e/try-1.log") == 'Running 3 tests using 1 worker' ]] ||
  fail "a killed try's log isn't Playwright's output alone: $(cat "$RUN/tmp/e2e/try-1.log")"
cat >"$W/bin/npm" <<EOF2
#!/usr/bin/env bash
echo "args=\$*" >"$W/npm.txt"
EOF2
suite
grep -qx -- "args=--prefix web run e2e -- --repeat-each=3 --retries=0 --forbid-only --workers=6 --output=$RUN/tmp/e2e/try-2" "$W/npm.txt" ||
  fail "after a killed try, the rerun wasn't the whole suite: $(cat "$W/npm.txt")"
echo ok
