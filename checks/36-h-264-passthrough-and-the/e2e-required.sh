#!/usr/bin/env bash
# Gate 36: the named Playwright tests exist. Gate 00's e2e check runs them three times (the
# @h264-perf test in its short version); the measure runs that one alone, in full.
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
E=desktop-h264.spec.ts
want $E "an AVC420 desktop passes H.264 through to the page"
want $E "an AVC444 desktop draws its main view"
want $E "a full primary on H.264 returns to passthrough at the next Epoch with a new decoder"
want $E "a reclaimed H.264 decoder loses the picture, and the primary comes back at the next Epoch"
want desktop-h264-perf.spec.ts "AVC420 passthrough client cost at 1080p @h264-perf"
echo ok
