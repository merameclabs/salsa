#!/usr/bin/env bash
# Gate 27: the named Playwright test exists in desktop-rdp.spec.ts. It runs in gate 00's
# e2e check, three times.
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
want desktop-rdp.spec.ts "an rdp desktop that sends Progressive shows over V and takes typing"
echo ok
