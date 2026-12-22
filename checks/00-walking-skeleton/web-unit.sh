#!/usr/bin/env bash
# Gate 00's `web.unit.junit`, a setup step of a check run: runs every web unit test once, as
# `npm test` does (web/package.json's `test` script), and leaves what they did in the run's
# directory, $GATE_RUN_DIR/web-unit/:
#   junit.xml   node's JUnit report: each test, with its file, and whether it passed, failed or was skipped
#   output.txt  the spec reporter's output and node's stderr, what `npm test` prints
#   exit        node's exit code
#   web-unit.sh [DIR]   writes DIR instead (require-web-tests.sh's own run of the suite)
#
# - `00.web.unit` and every gate's `web.unit-required` line read it (require-web-tests.sh), and
#   run no test. Were each of those 28 lines to run the whole suite again with the JUnit reporter
#   to read a few names out of it, that would be 7.5 s a line, 29 runs of the suite in a check run.
# - A test that fails isn't the step's failure: the report says so, and the lines that read it
#   fail and name it. The step fails when the suite didn't run: node found no test, or crashed
#   before it wrote its report. Then it leaves nothing, not an earlier try's either, and every
#   line that needs it is "not run".
# - It needs `00.web.build`: some suites load the WASM codecs it builds (git-ignored), which
#   must be this run's.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
root=${REPO_ROOT:-$(cd "$(dirname "$0")/../.." && pwd)}
out=${1:-${GATE_RUN_DIR:?web-unit.sh is run by a gate, or given a directory}/web-unit}
rm -rf "$out"
new=$(mktemp -d "$out.XXXXXX")
trap 'rm -rf "$new"' EXIT
# The suite is the test script's: node --test and its file patterns. The reporters go after
# `node --test`, before the patterns (after them, node takes them for patterns).
script=$(python3 -I -c 'import json, sys; print(json.load(open(sys.argv[1]))["scripts"]["test"])' "$root/web/package.json")
[[ $script == "node --test "* ]] || fail "web/package.json's test script isn't \`node --test …\`: $script"
reporters="--test-reporter=spec --test-reporter-destination=stdout --test-reporter=junit --test-reporter-destination=$new/junit.xml"
rc=0
(cd "$root/web" && sh -c "node --test $reporters ${script#node --test }") >"$new/output.txt" 2>&1 </dev/null || rc=$?
echo "$rc" >"$new/exit"
python3 -I - "$new" <<'PY' || { tail -n 40 "$new/output.txt" >&2; fail "the web unit tests didn't run (node --test exited $(cat "$new/exit"))"; }
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

d = Path(sys.argv[1])
try:
    cases = list(ET.parse(d / "junit.xml").iter("testcase"))
except (OSError, ET.ParseError) as e:
    sys.exit(f"no JUnit report: {e}")
if not cases:
    sys.exit("the JUnit report names no test")
failed = sum(1 for c in cases if c.find("failure") is not None or c.find("error") is not None)
skipped = sum(1 for c in cases if c.find("skipped") is not None)
files = len({c.get("file") for c in cases})
code = int((d / "exit").read_text())
verdict = "" if not (failed or code) else f"; node --test exited {code}: 00.web.unit, and any line that names a failed test, fail"
print(f"ok: {len(cases)} web unit tests in {files} files ran ({failed} failed, {skipped} skipped){verdict}")
PY
mv "$new" "$out"
trap - EXIT
