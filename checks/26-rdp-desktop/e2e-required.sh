#!/usr/bin/env bash
# Gate 26: the named Playwright tests exist in desktop-rdp.spec.ts and
# desktop-rdp-perf.spec.ts. They run in gate 00's e2e check, three times.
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
for t in "an rdp desktop opens over V and takes typing as scancodes" \
  "pointer moves, buttons and the wheel reach the rdp desktop at their position" \
  "keys held when the page loses focus are released in an rdp session" \
  "a viewer who joins an rdp session sees it over V and can't type into it" \
  "a dropped connection resumes an rdp session from a key frame" \
  "an rdp target refuses ?egress=rects"; do
  want desktop-rdp.spec.ts "$t"
done
want desktop-rdp-perf.spec.ts "RDP first frame and key-to-present over V @rdp-perf"
echo ok
