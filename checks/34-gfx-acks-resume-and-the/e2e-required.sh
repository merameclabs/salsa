#!/usr/bin/env bash
# Gate 34: the named Playwright tests exist. They run in gate 00's e2e check, three times; the
# @lifecycle-perf one also runs alone, with its numbers, in this gate's `pt_lifecycle` measure.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
list=$(bash "${REPO_ROOT:-.}/checks/00-walking-skeleton/e2e-list.sh") || fail "playwright --list failed"
want() { # FILE TITLE
  local lines
  lines=$(grep -F -- "$2" <<<"$list" || true)
  [[ $lines == *"$1"* ]] || fail "no Playwright test titled '$2' in $1"
}
L=desktop-lifecycle.spec.ts
want $L "a passthrough primary that resumes within the replay bound continues over passthrough"
want $L "a lean session resumes over passthrough after a drop"
want $L "a hidden page keeps its picture current and presents it at once when shown"
want $L "a passthrough primary away past its grace comes back over V in full"
want $L "a lean session away past its grace suppresses the target's output and comes back over passthrough"
want $L "a V viewer away past its grace gets a key frame when shown"
want $L "a reclaimed video decoder restarts from a key frame instead of failing the session"
want $L "a lost WebGL context continues over V in full and ends a lean session as display_lost"
want desktop-lifecycle-perf.spec.ts "client cost while hidden and away on a 1080p Progressive office stream @lifecycle-perf"
# Gate 33's two tests; gate 33's e2e-required.sh names them too.
want desktop-passthrough.spec.ts "a passthrough primary that resumes without its picture continues over V"
want desktop-passthrough.spec.ts "a lean session runs passthrough alone, refuses a join and ends when its primary closes it"
echo ok
