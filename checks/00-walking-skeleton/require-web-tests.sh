#!/usr/bin/env bash
# Shared by gate 00's `web.unit` and every gate's `web.unit-required` line: what the web unit
# tests did, read from the JUnit report of one run of them.
#   require-web-tests.sh --all              every test passed (node --test exited 0), as `npm test`
#   require-web-tests.sh "FILE: NAME"...    each named test is there, ran, wasn't skipped and passed:
#                                           a commented-out or skipped test doesn't count
# FILE is a test file's name (`lease.test.ts`), or its path under web/ where the name isn't
# enough (`app/src/workspace/lease.test.ts`): every test of that name in a file it names counts.
#
# In a check run the report is the run's own, $GATE_RUN_DIR/web-unit/, which the setup step
# `00.web.unit.junit` (web-unit.sh) wrote before the checks started. discover.py gives every line
# that runs this script, or a gate's web-unit-required.sh, that step. Run without one (by hand,
# or a line without the step), this runs the suite itself, as each line always did. So does a
# line's second try in the same run (when the runner tries a failed check once more): that try is a run of
# the tests of its own, as it was, and a test that fails only sometimes is found flaky, not failed.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
usage() {
  echo "usage: require-web-tests.sh --all | \"FILE: NAME\"..." >&2
  exit 2
}
(($# > 0)) || usage
for arg in "$@"; do
  [[ $arg == --all && $# == 1 ]] || [[ $arg == ?*": "?* && $arg != --all ]] || usage
done
here=$(cd "$(dirname "$0")" && pwd)
dir=${GATE_RUN_DIR:-}/web-unit
mark=$dir/read/${GATE_ID:-}.${GATE_NAMES:-all}
if [[ -n ${GATE_RUN_DIR:-} && -s $dir/junit.xml && ! -e $mark ]]; then
  mkdir -p "$dir/read" && : >"$mark"
else
  if [[ -n ${GATE_RUN_DIR:-} && -s $dir/junit.xml ]]; then
    echo "this line read the run's web unit tests once already (this is its second try): running them here" >&2
  elif [[ -n ${GATE_RUN_DIR:-} ]]; then
    echo "no $dir (the line doesn't have the step 00.web.unit.junit): running the web unit tests here" >&2
  fi
  own=$(mktemp -d "${GATE_TMP:-${TMPDIR:-/tmp}}/web-unit.XXXXXX")
  bash "$here/web-unit.sh" "$own/web-unit" >"$own/step.log" 2>&1 || {
    cat "$own/step.log" >&2
    exit 1
  }
  dir=$own/web-unit
fi
python3 -I - "$dir" "$@" <<'PY'
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

d, args = Path(sys.argv[1]), sys.argv[2:]
cases = list(ET.parse(d / "junit.xml").iter("testcase"))


def failed(tc):
    return tc.find("failure") is not None or tc.find("error") is not None


if args == ["--all"]:
    sys.stdout.write((d / "output.txt").read_text())
    code = int((d / "exit").read_text())
    if code:
        names = [f"'{tc.get('name')}' in {(tc.get('file') or '?').split('/web/', 1)[-1]}" for tc in cases if failed(tc)]
        sys.exit(f"FAIL: node --test exited {code}" + (": " + "; ".join(names) + " failed" if names else ""))
    print(f"ok: {len(cases)} web unit tests ran, and none failed")
    sys.exit(0)

problems = []
for arg in args:
    file, name = arg.split(": ", 1)
    found = [tc for tc in cases if tc.get("name") == name and ("/" + (tc.get("file") or "")).endswith("/" + file)]
    where = f"web/{file}" if "/" in file else f"web/**/{file}"
    if not found:
        problems.append(f"no test '{name}' in {where}")
    elif any(tc.find("skipped") is not None for tc in found):
        problems.append(f"'{name}' in {file} was skipped")
    elif any(failed(tc) for tc in found):
        problems.append(f"'{name}' in {file} failed")
if problems:
    sys.exit("FAIL: " + "; ".join(problems))
print(f"ok: {len(args)} required web unit test{'' if len(args) == 1 else 's'} ran and passed")
PY
