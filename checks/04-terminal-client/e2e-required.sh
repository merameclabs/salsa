#!/usr/bin/env bash
# Gate 04: the gate's named Playwright tests exist. They run in gate 00's e2e check.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
list=$(bash "${REPO_ROOT:-.}/checks/00-walking-skeleton/e2e-list.sh") || fail "playwright --list failed"
for t in "typeahead shows predictions underlined before the echo" \
  "typeahead predictions give way to the confirmed echo" \
  "typeahead rolls back a misprediction" "typeahead never shows a no-echo password" \
  "typeahead stays off on a short round trip and for viewers" \
  "typeahead shows a near link's keys before their echo, not underlined" \
  "typeahead never shows a no-echo password on a near link" \
  "screen-reader mode is off until the user turns it on" \
  "screen-reader mirror rows match the terminal" \
  "screen-reader live region announces new output once" \
  "screen-reader mirror follows the alternate screen" \
  "programs' colours reach the browser" "palette black renders black" \
  "the terminal recovers when its emulator crashes" \
  "measures echo and predicted echo in the browser @t3" \
  "measures main-thread long tasks with screen-reader mode on @sr-perf"; do
  grep -qF "$t" <<<"$list" || fail "no Playwright test titled '$t'"
done
echo ok
