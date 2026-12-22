#!/usr/bin/env bash
# Gate 37: the named Playwright tests exist in desktop-keyboard.spec.ts. They run in gate 00's e2e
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
for t in "a detected layout opens an rdp desktop in physical mode with that layout" \
  "with no layout detected an rdp desktop stays translated, and the setting overrides detection" \
  "the lock states reach an rdp desktop when it takes focus" \
  "Windows AltGr types its character on a vnc desktop, with no Control" \
  "with Cmd as Ctrl, Meta+C interrupts a command on a vnc desktop" \
  "on an Apple platform, a key pressed under Cmd is released with it" \
  "full screen locks the keyboard, and the escape chord leaves it" \
  "the Paste button sends the local clipboard, then Shift+Insert" \
  "without clipboard permission the Paste button says so and sends nothing"; do
  want desktop-keyboard.spec.ts "$t"
done
# Earlier gates' tests that the default must leave as they are: headless Chromium detects no layout,
# so translated stays the default there.
want desktop-input.spec.ts "an rdp desktop takes typing in translated mode by default"
want desktop-rdp.spec.ts "an rdp desktop opens over V and takes typing as scancodes"
echo ok
