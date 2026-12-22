#!/usr/bin/env bash
# The list of the Rust tests a check run makes once (gate 00's list-rust-tests.sh, the setup step
# `00.tests.list`), and what reads it (require-rust-tests.sh, every gate's `tests.required`), with
# a `cargo` that writes down each time it is called and answers as `cargo nextest list` does:
# - the step writes the run's list, and a line that reads it never calls cargo: that call waited
#   for the build lock while the tests compiled, 90 to 160 s for half a second of work;
# - the line still fails on a test that isn't there or is #[ignore]d, and names it;
# - a list that fails leaves none, not an earlier try's either, exits non-zero, and its log holds
#   the compiler's errors whole; a list of no tests fails;
# - run without a run's list (by hand), the line lists the tests itself, as it always did;
# - gatelib.sh tells discover.py which lines read the list (the fourth column of GATE_MODE=list),
#   which is how each gets the step: for a line that runs the script, and for no other;
# - the list is kept between runs (tools/checks/rust-tests-cache), in a workspace of its own whose
#   cargo writes dep-info as rustc does: a run that changes no Rust input copies it and calls no
#   cargo, and the lines pass on it; an edit of a crate (committed or not, a new test file too), of
#   a file a crate includes, of one a build script reads outside the repository, of an env var a
#   build read, or of the toolchain builds again; a run of every check (GATE_SCOPE=main) always
#   builds, and fails when the list kept for its key named other tests; a cache that can't answer
#   or keep fails nothing.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
real=${REPO_ROOT:?}
C0=$real/checks/00-walking-skeleton
W=$(mktemp -d "${GATE_TMP:?}/tests-list.XXXXXX")
mkdir -p "$W/bin" "$W/run" "$W/tmp"
cat >"$W/list.json" <<'JSON'
{"rust-suites": {
  "salsa::api": {"testcases": {
    "api_rejects_missing_or_wrong_token": {"ignored": false},
    "jobs::api_validates_tty_and_view": {"ignored": false},
    "slow::soak_for_an_hour": {"ignored": true}}},
  "salsa-proto": {"testcases": {"swp::swp_golden_vectors": {"ignored": false}}}}}
JSON
R=$W/repo
# The cargo: one line in $W/calls a call that builds or lists (its version is no build). `nextest
# list` writes dep-info as rustc does, in the workspace's target/ (what the build read: the crate,
# a doc it includes, the web client it embeds, a file outside the repository and an env var a build
# script reads) and prints $W/list.json; with $W/broken there, it fails as a build does, after 40
# lines of the compiler's errors. rustc answers its version from $W/rustc-version.
cat >"$W/bin/cargo" <<EOF2
#!/usr/bin/env bash
case "\$*" in -V | "nextest --version") echo "cargo-stand-in 1.0"; exit 0 ;; esac
echo "\$*" >>"$W/calls"
if [[ -e $W/broken ]]; then
  for i in \$(seq 1 40); do echo "error[E0425]: cannot find value \\\`gone_\$i\\\` in this scope" >&2; done
  exit 101
fi
mkdir -p $R/target/debug/deps $R/target/debug/build/a-1
printf '%s\n' "$R/target/debug/deps/a-1: crates/a/src/lib.rs docs/guide.md $R/web/dist/app.js" '' \\
  "# env-dep:A_VERSION=\$A_VERSION" >$R/target/debug/deps/a-1.d
printf '%s\n' "cargo:rerun-if-changed=$W/outside.txt" "cargo:rerun-if-env-changed=A_FLAVOUR" \\
  >$R/target/debug/build/a-1/output
cat "$W/list.json"
EOF2
printf '#!/usr/bin/env bash\ncat "%s"\n' "$W/rustc-version" >"$W/bin/rustc"
echo "rustc 1.99.1" >"$W/rustc-version"
chmod +x "$W/bin/cargo" "$W/bin/rustc"
echo "read by a build script" >"$W/outside.txt"
# The workspace: a crate with a test file, a doc it includes, a doc nothing reads, an e2e spec, and
# the web client's build (ignored, as web/dist is).
mkdir -p "$R/crates/a/src" "$R/crates/a/tests" "$R/docs" "$R/web/tests" "$R/web/dist"
printf '[workspace]\nmembers = ["crates/*"]\n' >"$R/Cargo.toml"
echo "# lock" >"$R/Cargo.lock"
printf '[package]\nname = "a"\n' >"$R/crates/a/Cargo.toml"
echo 'pub const GUIDE: &str = include_str!("../../../docs/guide.md");' >"$R/crates/a/src/lib.rs"
echo '#[test] fn api_rejects_missing_or_wrong_token() {}' >"$R/crates/a/tests/api.rs"
echo "the guide" >"$R/docs/guide.md"
echo "the readme" >"$R/docs/readme.md"
echo "test('x', () => {});" >"$R/web/tests/x.spec.ts"
echo "app" >"$R/web/dist/app.js"
printf '/target/\n/web/dist/\n' >"$R/.gitignore"
git -C "$R" init -q
git -C "$R" add -A
git -C "$R" -c user.name=t -c user.email=t@t commit -qm base
export SALSA_TESTS_LIST_CACHE=$W/cache A_VERSION=1
unset A_FLAVOUR
PATH=$W/bin:$PATH
calls() { wc -l <"$W/calls" 2>/dev/null || echo 0; }

# step [SCOPE]: list-rust-tests.sh as the gate runs it, in the workspace, in the run $W/run, in a
# check run of that scope (none: by hand). Sets rc; its output in $W/step.log.
step() {
  rc=0
  (cd "$R" && env -u GATE_SCOPE GATE_RUN_DIR="$W/run" ${1:+GATE_SCOPE=$1} bash "$C0/list-rust-tests.sh") \
    >"$W/step.log" 2>&1 || rc=$?
}
# line [NAME…]: require-rust-tests.sh as a gate's line runs it. Sets rc; its output in $W/line.log.
line() {
  rc=0
  GATE_RUN_DIR=$W/run GATE_TMP=$W/tmp bash "$C0/require-rust-tests.sh" "$@" >"$W/line.log" 2>&1 || rc=$?
}

# --- The step writes the list, and the lines read it ------------------------------------------------------
step
((rc == 0)) || fail "the step exited $rc: $(cat "$W/step.log")"
cmp -s "$W/run/rust-tests.json" "$W/list.json" || fail "the run's list isn't what cargo nextest list printed"
grep -qxF 'ok: 4 tests in 2 binaries' "$W/step.log" || fail "the step's last word: $(cat "$W/step.log")"
[[ $(cat "$W/calls") == "nextest list --workspace --locked --message-format json" ]] ||
  fail "the step didn't list the whole workspace once: $(cat "$W/calls")"
[[ $(ls "$W/run") == rust-tests.json ]] || fail "the step left more than the list in the run: $(ls "$W/run")"

line api_rejects_missing_or_wrong_token api_validates_tty_and_view swp_golden_vectors
((rc == 0)) || fail "a line whose tests are all there exited $rc: $(cat "$W/line.log")"
grep -qxF 'ok: 3 required tests exist and run' "$W/line.log" || fail "the line's last word: $(cat "$W/line.log")"
line api_rejects_missing_or_wrong_token no_such_test also_missing
((rc == 1)) || fail "a line with two tests that aren't there exited $rc, want 1"
grep -qxF 'FAIL: no Rust test named no_such_test, also_missing' "$W/line.log" ||
  fail "a missing test isn't named: $(cat "$W/line.log")"
line swp_golden_vectors soak_for_an_hour
((rc == 1)) || fail "a line with an ignored test exited $rc, want 1"
grep -qxF 'FAIL: these required tests are #[ignore]d: soak_for_an_hour' "$W/line.log" ||
  fail "an ignored test isn't named: $(cat "$W/line.log")"
line
((rc == 2)) || fail "a line that names no test exited $rc, want a usage error (2)"
(($(calls) == 1)) || fail "a line that had the run's list called cargo: $(cat "$W/calls")"

# --- A list that fails leaves none ------------------------------------------------------------------------
touch "$W/broken"
step
((rc != 0)) || fail "the step passed though cargo failed"
[[ ! -e $W/run/rust-tests.json ]] || fail "a list that failed left the earlier one: a line would read a stale list"
[[ -z $(ls "$W/run") ]] || fail "a list that failed left files in the run: $(ls "$W/run")"
(($(grep -c 'error\[E0425\]' "$W/step.log") == 40)) || fail "the step's log doesn't hold the compiler's errors whole"
[[ $(tail -n 1 "$W/step.log") == "FAIL: cargo nextest list failed" ]] || fail "the step's last word: $(tail -n 1 "$W/step.log")"
# A line run all the same (by name, after the step failed) has no list: it lists, and fails as cargo does.
line swp_golden_vectors
((rc == 1)) || fail "a line with no list and a cargo that fails exited $rc, want 1"
grep -q 'FAIL: cargo nextest list failed' "$W/line.log" || fail "the line doesn't say the list failed: $(cat "$W/line.log")"
rm "$W/broken"

echo '{"rust-suites": {"salsa::api": {"testcases": {}}}}' >"$W/full.json"
mv "$W/list.json" "$W/kept.json" && mv "$W/full.json" "$W/list.json"
step
((rc != 0)) || fail "the step passed on a list of no tests"
grep -qxF 'FAIL: cargo nextest list named no test' "$W/step.log" || fail "a list of no tests: $(cat "$W/step.log")"
[[ -z $(ls "$W/run") ]] || fail "a list of no tests left files in the run: $(ls "$W/run")"
mv "$W/kept.json" "$W/list.json"

# --- Without a run's list, the line lists the tests itself ------------------------------------------------
before=$(calls)
line swp_golden_vectors
((rc == 0)) || fail "a line with no list in the run exited $rc: $(cat "$W/line.log")"
(($(calls) == before + 1)) || fail "a line with no list in the run didn't list the tests itself"
grep -q "listing the tests here" "$W/line.log" || fail "a line that lists the tests itself in a run doesn't say so"
rc=0
(cd "$W" && env -u GATE_RUN_DIR -u GATE_TMP TMPDIR="$W/tmp" bash "$C0/require-rust-tests.sh" swp_golden_vectors no_such_test) \
  >"$W/hand.log" 2>&1 || rc=$?
if ((rc != 1)) || ! grep -qxF 'FAIL: no Rust test named no_such_test' "$W/hand.log"; then
  fail "by hand, outside a run: exit $rc, $(cat "$W/hand.log")"
fi
# The step again, after all that: the list is back, and a line reads it.
step
((rc == 0)) || fail "the step, run again, exited $rc: $(cat "$W/step.log")"
before=$(calls)
line swp_golden_vectors
((rc == 0 && $(calls) == before)) || fail "after the step ran again, a line exited $rc or called cargo"

# --- The list is kept, by the Rust inputs -----------------------------------------------------------------
# Every step above ran as by hand, which builds as a run of every check does, and kept its list.
# kept SCOPE WHAT: the step, in a run of SCOPE, copies the list kept and calls no cargo.
kept() {
  local before
  before=$(calls)
  step "$1"
  ((rc == 0)) || fail "$2: the step exited $rc: $(cat "$W/step.log")"
  (($(calls) == before)) || fail "$2: the step built, though no Rust input changed: $(cat "$W/step.log")"
  cmp -s "$W/run/rust-tests.json" "$W/list.json" || fail "$2: the run's list isn't the one kept"
  [[ $(tail -n 1 "$W/step.log") == "ok: 4 tests in 2 binaries, the list kept for these Rust inputs (no build)" ]] ||
    fail "$2: the step's last word: $(cat "$W/step.log")"
  [[ $(ls "$W/run") == rust-tests.json ]] || fail "$2: the step left more than the list in the run: $(ls "$W/run")"
}
# built SCOPE WHAT: the step, in a run of SCOPE, builds and lists.
built() {
  local before
  before=$(calls)
  step "$1"
  ((rc == 0)) || fail "$2: the step exited $rc: $(cat "$W/step.log")"
  (($(calls) == before + 1)) || fail "$2: the step took a kept list: $(cat "$W/step.log")"
  [[ $(tail -n 1 "$W/step.log") == "ok: 4 tests in 2 binaries" ]] || fail "$2: the step's last word: $(cat "$W/step.log")"
  cmp -s "$W/run/rust-tests.json" "$W/list.json" || fail "$2: the run's list isn't what cargo nextest list printed"
}
commit() { git -C "$R" add -A && git -C "$R" -c user.name=t -c user.email=t@t commit -qm "$1"; }
kept merge "a change's run of the workspace the last list was made of"
line api_rejects_missing_or_wrong_token swp_golden_vectors
((rc == 0)) || fail "a line on the kept list exited $rc: $(cat "$W/line.log")"
line no_such_test
((rc == 1)) || fail "a line on the kept list with a test that isn't there exited $rc, want 1"
kept only "a run of a check by its name"
echo more >>"$R/docs/readme.md"
echo "test('y', () => {});" >"$R/web/tests/y.spec.ts"
echo "app, built again" >"$R/web/dist/app.js"
kept merge "a change to a doc nothing includes, an e2e spec and the web client's build"
commit docs
kept merge "that change, committed"
# A Rust input, edited: built once, then kept, committed or not.
echo '// more' >>"$R/crates/a/src/lib.rs"
built merge "an edit of a crate's source, not committed"
kept merge "the same edit, again"
commit crate
kept merge "the same edit, committed"
echo '#[test] fn new_test() {}' >"$R/crates/a/tests/new.rs"
built merge "a new test file in a crate, that nothing names"
echo "the guide, longer" >>"$R/docs/guide.md"
built merge "an edit of a doc a crate includes"
echo "lock 2" >>"$R/Cargo.lock"
built merge "an edit of Cargo.lock"
echo "changed" >>"$W/outside.txt"
built merge "an edit of a file outside the repository that a build script reads"
A_VERSION=2 built merge "a change of an env var that a crate reads"
A_VERSION=2 kept merge "the same env var, again"
kept merge "the env var as it was"
A_FLAVOUR=x built merge "an env var that a build script declared, set"
echo "rustc 1.100.0" >"$W/rustc-version"
built merge "another rustc"
# A run of every check always builds, and fails when the list kept for its key named other tests:
# the stand-in's list changes though no input it records did, as a key that misses one would.
built main "a run of every check, with a list kept"
sed -i 's/"swp::swp_golden_vectors"/"swp::swp_golden_vectors_v2"/' "$W/list.json"
step main
((rc == 1)) || fail "a run of every check passed though the kept list named other tests: $(cat "$W/step.log")"
grep -qF 'FAIL: the list kept for these Rust inputs named other tests than the build: its key misses an input' "$W/step.log" ||
  fail "a run of every check doesn't say its key misses an input: $(cat "$W/step.log")"
grep -qF 'swp::swp_golden_vectors_v2' "$W/step.log" || fail "a run of every check doesn't name the test that differs: $(cat "$W/step.log")"
cmp -s "$W/run/rust-tests.json" "$W/list.json" || fail "a run of every check left no list, or the kept one"
kept merge "a change's run after a run of every check found a key that missed an input (it kept the build's list)"
# A cache that can't answer or keep fails nothing: the step builds.
echo "not a directory" >"$W/not-a-dir"
SALSA_TESTS_LIST_CACHE=$W/not-a-dir built merge "a cache that is a file"
grep -qF "warning: the list wasn't kept for the next run" "$W/step.log" || fail "a cache that can't keep doesn't say so: $(cat "$W/step.log")"

# --- Which lines read the list ----------------------------------------------------------------------------
mkdir -p "$W/gate"
cat >"$W/gate/gate.sh" <<'EOF2'
source "$REPO_ROOT/tools/checks/gatelib.sh"
C0="$REPO_ROOT/checks/00-walking-skeleton"
check tests.required -- bash "$C0/require-rust-tests.sh" a_test \
  another_test
check plain -- bash -c 'echo require-rust-tests.sh is only named here'
check slow.tests-required --timeout 60 -- bash "$C0/require-rust-tests.sh" a_test
measure perf --timeout 300 -- bash "$C0/perf.sh"
budget size -- true
EOF2
listed=$(REPO_ROOT=$real GATE_MODE=list GATE_ID=list GATE_RESULTS=/dev/null GATE_DIR=$W/gate \
  GATE_LOGDIR=/dev/null GATE_TMP=/dev/null GATE_RUN_DIR=/dev/null GATE_STAGE=any bash "$W/gate/gate.sh")
want=$(printf 'check\ttests.required\t900\ttests-list\ncheck\tplain\t900\t\ncheck\tslow.tests-required\t60\ttests-list\nmeasure\tperf\t300\t\nbudget\tsize\t900\t')
[[ $listed == "$want" ]] || fail "gatelib.sh lists the lines as: $(printf '%s' "$listed" | cat -A)"
echo ok
