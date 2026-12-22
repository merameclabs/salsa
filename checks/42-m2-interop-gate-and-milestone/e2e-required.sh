#!/usr/bin/env bash
# Gate 42: the named Playwright tests exist. Gate 00's e2e check runs them,
# three times.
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
E=desktop-interop.spec.ts
want $E "the compositor equals salsa frame frame by frame on the Windows hosts' Text fixtures"
want $E "the Windows hosts' H.264 fixtures draw within 33 dB of salsa frame in the page"
echo ok
