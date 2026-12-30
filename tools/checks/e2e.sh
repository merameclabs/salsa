#!/usr/bin/env bash
# The browser end-to-end suite, as two checks:
#
# - `e2e` (e2e.sh): the whole suite, each test three times with no retries: a test that passes
#   two times in three is flaky, and flaky is failed. It is a deep check: `just gate --all` runs
#   it, and no change waits for it.
# - `e2e.changed` (e2e.sh changed): what a change waits for. The spec files the change itself
#   adds or edits ($GATE_CHANGED), and the tests of other spec files that pin what it changes
#   (e2e_pins.py: a list of names it changes, a list of a family of names it adds one to, a
#   string it removes, a module of web/ a spec calls by name, a guide's picture of what the app
#   draws, an API operation whose answer it alters, an answer a test writes out itself that lacks a
#   member the change makes the API require, a keyboard walk past a focusable control it
#   adds), each test once, each narrowed to its test (FILE:LINE) where it can be.
#   `e2e_pins.py backtest` says what the rules pick over the history.
#
# It runs this run's release build (`00.build.release`, which this check needs). Without these two
# variables global-setup.ts takes target/debug/, which is for `just e2e`: no check builds it, and
# it is three times slower where a test runs `salsa-dev` for its picture (desktop-interop's `gfx
# replay`).
#
# Each try writes Playwright's output (a failed test's error-context.md, its trace, what it saved
# with testInfo.outputPath) to a directory of its own in the run, <run>/tmp/e2e/try-N/, N counting
# the tries of this run: Playwright empties its output directory as it starts, so with one
# directory a second try would delete the first failure's evidence. A try that passes leaves
# nothing there (`retain-on-failure` keeps a failed test's files only, and the directory is
# removed). A failed one ends its log with that directory and the names of the tests that failed.
#
# While the suite runs, a recorder of the host's whole-VM pauses and slow stretches
# (tools/vm-pauses) writes to the run's <run>/logs/vm-pauses.log, as for a gate's line
# (gate-line.sh), and a failed try's log ends with the pauses and the slow stretches that
# overlapped it, or none: a try whose tests all ran several times their usual, past their
# deadlines, ran in a slow stretch, and its line says whether the CPUs were shared, and with whom,
# or the host ran them slower.
#
# A try after a failed one in the same run (whoever runs the check again in the run's directory)
# runs again only the spec files whose tests failed in it (e2e_pins.py failed, from its Playwright
# output, kept beside its directory as try-N.log), of each what it ran (e2e.changed's FILE:LINE),
# each test as many times as before: a second try is there to tell a flake from a failure, and
# the tests that passed had their tries. When the try's output can't say every failed test (an
# error outside the tests, tests that didn't run, a try cut short), the next one runs everything
# again.
#
# A change that fixes a test that failed on main runs `e2e` on its own code (`just gate --only
# e2e`). Given `GATE_MAIN_LOG`, the log of the check's failed run on main, and GATE_SCOPE=merge,
# it runs the spec files that failed there, three times; without it, or when that log can't say
# every failed test, the whole suite.
#
# `e2e` runs on six workers, and `e2e.changed` on three. `e2e` is `alone` (discover.py): it wants
# the machine to itself. On 7 cores, one pass of the suite (713 tests, 2026-12-21):
#   workers  one pass  test seconds  CPU busy (mean, 90th percentile)
#   4        671 s     2631
#   5        620 s     2896          62%, 82%
#   6        597 s     3314          73%, 91%
# and no test failed on either. The machine is near full at six: the sixth worker bought 4% over
# the fifth, its tests' own seconds 14% more, so a seventh buys little and puts the deadlines and
# the measures (@audio-perf, @video-perf) under more load.
#
# What keeps `e2e` under its 2400 s timeout as specs are added: the workers, and
# tools/checks/e2e-room, which fails when the newest whole run of this script took over 80% of the
# timeout, with that run's slowest spec files and tests, while it still fits. A run cut off by its
# timeout says nothing of the tests it didn't reach. The next room is the suite's own: the slowest
# spec files (e2e-room lists them) or what runs three times that needn't.
#
# checks/scratch/e2e-check.sh holds this, which spec files a change runs, where a try's output
# goes, and the workers.
set -euo pipefail
workers=6
[[ ${1:-} == changed ]] && workers=3
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
pauses=$here/../../tools/vm-pauses
cd "${GATE_ROOT:?e2e.sh is run by just gate (tools/checks/run)}"
run=${GATE_RUN_DIR:?e2e.sh is run by just gate (tools/checks/run)}
export SALSA_BIN="$GATE_ROOT/target/release/salsa" SALSA_DEV_BIN="$GATE_ROOT/target/release/salsa-dev"
for bin in "$SALSA_BIN" "$SALSA_DEV_BIN"; do
  [[ -x $bin ]] || {
    echo "e2e: $bin is missing: 00.build.release builds it" >&2
    exit 1
  }
done
specs=()
repeat=3
if [[ ${1:-} == changed ]]; then
  repeat=1
  # The change's paths, one a line. A spec file it deleted isn't there to run.
  while IFS= read -r path; do
    [[ $path == web/tests/e2e/*.spec.ts && -f $path ]] && specs+=("${path#web/}")
  done <"${GATE_CHANGED:?e2e.sh is run by just gate (tools/checks/run)}"
  edited=${#specs[@]}
  # The tests of the other spec files that pin what the change changes, against the main it will
  # merge into (origin/main, or main), as FILE or FILE:LINE.
  main=origin/main
  git rev-parse -q --verify "$main^{commit}" >/dev/null || main=main
  base=$(git merge-base "$main" HEAD) || {
    echo "e2e.changed: no merge base of $main and HEAD, so no base to read the change's pins against" >&2
    exit 1
  }
  picks=$(python3 -I "$here/e2e_pins.py" select --base "$base" --changed "$GATE_CHANGED") || {
    echo "e2e.changed: e2e_pins.py failed" >&2
    exit 1
  }
  while IFS= read -r line; do
    case $line in
    '') ;;
    '#'*) echo "${line#'# '}" ;;
    *) specs+=("$line") ;;
    esac
  done <<<"$picks"
  if [[ ${#specs[@]} -eq 0 ]]; then
    echo "e2e.changed: this change adds or edits no spec file, and no other spec's test pins what it changes"
    exit 0
  fi
  echo "e2e.changed: $edited spec file(s) the change adds or edits, $((${#specs[@]} - edited)) test(s) or file(s) that pin what it changes"
fi
# Which check this try is of: e2e and e2e.changed both keep their tries here.
# The `video` server (global-setup.ts) is a salsa with its own H.264, which the build that ships
# doesn't have, and salsa frame's picture of a host's H.264 is such a salsa-dev's
# (desktop-helpers.ts's h264DevBin): tools/checks/h264-build.sh's. The whole suite has it from the step 36.build.h264
# (discover.py); a change's run builds it here, and only when a test it runs is on that server.
h264=$GATE_ROOT/target/h264/release/salsa
if [[ ${1:-} == changed ]]; then
  on_h264=$(python3 -I "$here/e2e_pins.py" h264 --root web "${specs[@]}") || {
    echo "e2e.changed: e2e_pins.py failed" >&2
    exit 1
  }
  if [[ -n $on_h264 ]]; then
    echo "e2e.changed: Salsa's own H.264 is built, for ${on_h264//$'\n'/, }"
    bash "$here/h264-build.sh" >&2
    export SALSA_H264_BIN=$h264 SALSA_H264_DEV_BIN=$h264-dev
  fi
else
  [[ -x $h264 ]] || {
    echo "e2e: $h264 is missing: 36.build.h264 builds it" >&2
    exit 1
  }
  export SALSA_H264_BIN=$h264 SALSA_H264_DEV_BIN=$h264-dev
fi
who=${GATE_CHECK:-e2e${1:+.$1}}
kept=$run/tmp/e2e
mkdir -p "$kept"
n=1
while [[ -e $kept/try-$n ]]; do n=$((n + 1)); done
out=$kept/try-$n
mkdir "$out"
# failed_in LOG: the spec files whose tests failed in a Playwright run's LOG, into `again`.
again=()
failed_in() {
  local f
  again=()
  # A spec file the change has since deleted or renamed isn't there to run (a renamed one is the
  # change's own, which e2e.changed runs).
  while IFS= read -r f; do
    if [[ -f web/$f ]]; then again+=("$f"); fi
  done < <(python3 -I "$here/e2e_pins.py" failed "$1" || true)
}
# The try before this one of the same check, in this run, failed (a passing try leaves nothing).
last=0
for ((k = n - 1; k >= 1; k--)); do
  if [[ -f $kept/try-$k.check && $(<"$kept/try-$k.check") == "$who" ]]; then
    last=$k
    break
  fi
done
if ((last)); then
  failed_in "$kept/try-$last.log"
  if ((${#again[@]})); then
    echo "e2e: try $n runs again only the ${#again[@]} spec file(s) whose tests failed in try $last: ${again[*]#tests/e2e/}"
    # Of each file, what try $last ran of it: e2e.changed's FILE:LINE stays that one test.
    narrowed=()
    for f in "${again[@]}"; do
      had=0
      for s in "${specs[@]}"; do
        if [[ $s == "$f" || $s == "$f":* ]]; then
          narrowed+=("$s")
          had=1
        fi
      done
      ((had)) || narrowed+=("$f")
    done
    specs=("${narrowed[@]}")
  else
    echo "e2e: try $last's output can't say every test that failed in it: try $n runs all it ran again"
  fi
elif [[ $who == e2e && ${GATE_SCOPE:-} == merge && -n ${GATE_MAIN_LOG:-} ]]; then
  failed_in "$GATE_MAIN_LOG"
  if ((${#again[@]})); then
    echo "e2e: a fix: the ${#again[@]} spec file(s) whose tests failed on main ($GATE_MAIN_LOG), the next run of every check the rest: ${again[*]#tests/e2e/}"
    specs=("${again[@]}")
  else
    echo "e2e: main's log ($GATE_MAIN_LOG) can't say every test that failed there: the whole suite"
  fi
fi
echo "$who" >"$kept/try-$n.check"
echo "e2e: ${#specs[@]} spec file(s) named (0 means the whole suite); try $n's output: $out"
pauses_log=${GATE_RUN_LOGS:-$run/logs}/vm-pauses.log
mkdir -p "${pauses_log%/*}"
: >>"$pauses_log" # there from the start, though the recorder takes a moment to start
since=$(date +%s.%N) # wall clock: vm-pauses during takes the epoch's seconds
python3 -I "$pauses" record "$pauses_log" &
recorder=$!
# (`|| true` on both: under `set -e` the kill of a recorder already stopped made every failed try
# exit 1, not as npm did.)
trap 'kill "$recorder" 2>/dev/null || true; wait "$recorder" 2>/dev/null || true' EXIT
# Playwright's output, kept beside its directory (which it empties as it starts) for the next try.
# Through watch.py, not `| tee`: the try ends when npm does. A runner SIGKILLed (out of memory)
# leaves global setup's servers holding the pipe, and `tee` waited for them until the check's
# timeout (2400 s); watch.py ends what the suite left and says so.
set +e
python3 -I "$here/../../tools/e2e-run/watch.py" --as e2e "$kept/try-$n.log" -- \
  npm --prefix web run e2e -- "${specs[@]}" --repeat-each="$repeat" --retries=0 --forbid-only --workers="$workers" --output="$out"
rc=$?
set -e
if ((rc == 0)); then
  rm -rf "$out" "$kept/try-$n.log" "$kept/try-$n.check"
  rmdir "$kept" 2>/dev/null || true
  exit 0
fi
# What the failed tests left, by name: error-context.md says which test it was. A failed test is
# one with an error context or a trace (`retain-on-failure`); a passing test's own files
# (testInfo.outputPath) stay in the directory but aren't listed.
echo
echo "== e2e: try $n failed (exit $rc). Its tests' output is kept in $out"
found=0
for dir in "$out"/*/; do
  [[ -f $dir/error-context.md || -f $dir/trace.zip ]] || continue
  found=1
  name=$(sed -n 's/^- Name: //p' "$dir/error-context.md" 2>/dev/null | head -n1) || true
  files=("$dir"*)
  files=("${files[@]##*/}")
  echo "  ${name:-${dir%/}}: ${dir%/}/ (${files[*]})"
done
((found)) || echo "  nothing: no test left output (the failure was before or outside the tests)"
# A worker SIGKILLed takes its test with it, and the runner says no more than that. The killer is
# whatever guards the machine's memory, never the test: said here, so that whoever reads the log
# doesn't hunt a race in the test.
killed=$(grep -c 'worker process exited unexpectedly (code=null, signal=SIGKILL)' "$kept/try-$n.log" 2>/dev/null) || true
if ((killed)); then
  echo "  $killed test(s) lost their Playwright worker to a SIGKILL: the machine ran short of memory (the kernel's" \
    "or systemd's out-of-memory kill), not the test"
fi
# Stopped first: a slow stretch still open is written as the recorder ends.
until=$(date +%s.%N) # wall clock: vm-pauses during takes the epoch's seconds
kill "$recorder" 2>/dev/null || true
wait "$recorder" 2>/dev/null || true
printf '== '
python3 -I "$pauses" during "$pauses_log" "$since" "$until" || true
exit "$rc"
