#!/usr/bin/env bash
# Gate 41: the named Playwright tests exist. Gate 00's e2e check runs them three times (the
# @play-perf test in its short version); the measure runs that one alone, in full.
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
E=desktop-playback.spec.ts
want $E "a vnc desktop's recording plays back to its last picture, and pauses while the page is hidden"
want $E "seeking shows the picture the recording held at that moment"
want $E "an rdp passthrough recording plays back to the live session's last picture"
want $E "an H.264 recording plays back with its colours"
want $E "a recording's sound plays at 1x to 8x in step with the picture, and not at 16x"
want $E "an agent's desktop recording lists its calls, and a click seeks to one"
want $E "the recorded pointer is drawn where it was"
want $E "a tampered desktop recording shows an error and draws nothing"
want desktop.spec.ts "a closed desktop session's recording is listed with a Play link"
want desktop-playback-perf.spec.ts "desktop playback: ready, seeks and presents on a 1080p Progressive office recording @play-perf"
echo ok
