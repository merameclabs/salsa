#!/usr/bin/env bash
# Gate 49: the named Playwright tests exist in desktop-broker.spec.ts. They run in gate 00's e2e
# check, three times.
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
want desktop-broker.spec.ts "a desktop over V through the GPU broker shows the X screen's colours"
want desktop-broker.spec.ts "desktops share one GPU broker, and its surfaces are zeroed before reuse"
echo ok
