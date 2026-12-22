#!/usr/bin/env bash
# Gate 00's `tests.list`, a setup step of a check run: builds the workspace's test binaries and
# writes what `cargo nextest list` says of them to $GATE_RUN_DIR/rust-tests.json, once a run.
#
# - Every line that runs require-rust-tests.sh reads that file (70 lines, one or more a gate), and
#   `rust.test` runs the binaries this built. So cargo's build lock is taken for the tests once,
#   before the checks start side by side. Were each of those lines to run `cargo nextest list`
#   itself, it would be half a second of work, and up to 160 s of waiting for the lock while clippy
#   and then rust.test compiled, holding 4 of the run's 5 jobs.
# - The file is the run's own: a run directory is never used twice, and a list that failed leaves
#   none. The compiler's errors go to this step's log, whole: a test that doesn't compile fails here.
# - A list is kept between runs, by what cargo read to make it (tools/checks/rust-tests-cache says
#   what the key is, and why it is enough). A run whose change touches none of that (a doc, an e2e
#   spec, the web client) copies the list kept: well under a second, where the build took 70 to
#   290 s. `rust.test` then builds the binaries itself, as `cargo nextest run` does. When every
#   run built them, that was 165 min in three days, 62 of it in runs with no Rust change.
# - Main's run of every check (GATE_SCOPE=main, and a run by hand) always builds, and
#   fails if the list kept for the same key named other tests: a key that missed an input.
set -euo pipefail
out=${GATE_RUN_DIR:?list-rust-tests.sh is run by a gate}/rust-tests.json
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
cache=(python3 -I "$here/../../tools/checks/rust-tests-cache")
rm -f "$out"
new=$(mktemp "$out.XXXXXX")
kept=$(mktemp "$out.kept.XXXXXX")
trap 'rm -f "$new" "$kept"' EXIT
# The cache never fails the step by itself: one that can't answer is a miss, and one that can't
# keep the list costs the next run its build. Each says why in the log.
tree=$("${cache[@]}" snapshot) || tree=
hit=
if [[ -n $tree ]] && "${cache[@]}" lookup "$tree" "$kept"; then
  hit=1
fi
count() {
  python3 -I - "$1" <<'PY'
import json
import sys

suites = json.load(open(sys.argv[1])).get("rust-suites", {})
tests = sum(len(s.get("testcases", {})) for s in suites.values())
if not tests:
    sys.exit("FAIL: cargo nextest list named no test")
print(f"{tests} tests in {len(suites)} binaries")
PY
}
if [[ -n $hit && ${GATE_SCOPE:-main} != main ]]; then
  n=$(count "$kept")
  mv "$kept" "$out"
  echo "ok: $n, the list kept for these Rust inputs (no build)"
  exit 0
fi
if ! cargo nextest list --workspace --locked --message-format json >"$new"; then
  echo "FAIL: cargo nextest list failed" >&2
  exit 1
fi
n=$(count "$new")
if [[ -n $tree ]]; then
  "${cache[@]}" store "$tree" "$new" || echo "warning: the list wasn't kept for the next run" >&2
fi
if [[ -n $hit ]] && ! "${cache[@]}" same "$kept" "$new"; then
  mv "$new" "$out" # the build's list is right: the run's lines may read it
  echo "FAIL: the list kept for these Rust inputs named other tests than the build: its key misses an input (tools/checks/rust-tests-cache)" >&2
  exit 1
fi
mv "$new" "$out"
trap - EXIT
rm -f "$kept"
echo "ok: $n"
