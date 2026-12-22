#!/usr/bin/env bash
# Gate 35: the named Playwright tests exist. They run in gate 00's e2e check, three times.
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
E=desktop-epochs.spec.ts
want $E "a passthrough primary away past its grace returns to passthrough at the next Epoch"
want $E "a full primary that lost its WebGL context returns to passthrough at the next Epoch"
echo ok
