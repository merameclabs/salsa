#!/usr/bin/env bash
# Gate 51: the named Playwright test exists in t4-perf.spec.ts. It runs in gate 00's e2e check,
# three times, and alone in this gate's `measure t4`.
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
want t4-perf.spec.ts "an ssh terminal's first paint and a kerberos rdp desktop's first present, from the click @t4-perf"
echo ok
