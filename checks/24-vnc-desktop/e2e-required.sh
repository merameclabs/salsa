#!/usr/bin/env bash
# Gate 24: the named Playwright tests exist in desktop.spec.ts and desktop-perf.spec.ts. They
# run in gate 00's e2e check, three times.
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
for t in "a vnc target opens as a desktop whose pixels equal the X server's screenshot" \
  "pointer moves, buttons and the wheel reach the X server at their position" \
  "typing reaches the desktop's shell, and keys held when the page loses focus are released" \
  "the desktop follows the server's resize" \
  "a dropped connection resumes and repaints the desktop" \
  "a viewer who joins sees the desktop and can't type into it" \
  "a closed desktop session's recording is listed with a Play link" \
  "input pauses while a desktop session's recording is behind"; do
  want desktop.spec.ts "$t"
done
want desktop-perf.spec.ts "desktop first frame and key-to-present latency @desktop-perf"
echo ok
