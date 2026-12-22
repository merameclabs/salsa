#!/usr/bin/env bash
# Gate 57: the named Playwright tests exist. They run in gate 00's e2e check, three times.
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
want app-recordings.spec.ts "a closed terminal session is found in Recordings by its target, kind and date, and plays back to its last screen @app"
want app-recordings.spec.ts "an agent's desktop recording plays back, and its calls beside it seek to each call @app"
want app-recordings.spec.ts "a tampered recording shows that it fails verification, and plays nothing @app"
want app-recordings.spec.ts "a person reads only their own recordings, and an admin and an auditor read everyone's @app"
want app-recordings.spec.ts "every request the recordings walk makes is an operation of api/openapi.json @app"
want app-skipped-lines.spec.ts "a skipped-lines marker in a live terminal shows its lines, from a click and from the session's menu @app"
want app-skipped-lines.spec.ts "an ended session's marker points to its recording @app"
want app-recordings-keyboard.spec.ts "a recording is found, played, sought and its speed changed with the keyboard alone, at a tablet's width @app"
want app-recordings-a11y.spec.ts "no axe violation in Recordings, a recording, its player and calls, and the skipped-lines dialog, in either theme @app"
echo ok
