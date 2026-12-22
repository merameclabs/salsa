#!/usr/bin/env bash
# Gate 29: the named Playwright tests exist in desktop-input.spec.ts and desktop-clipboard.spec.ts.
# They run in gate 00's e2e check, three times.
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
for t in "composed text reaches a vnc desktop: accents, CJK and emoji" \
  "an rdp desktop takes typing in translated mode by default" \
  "the toolbar sends Ctrl+Alt+Del, Win and Alt+Tab to the X server" \
  "the escape chord moves focus out of the desktop, and the hint names it" \
  "the escape chord moves focus out of a terminal" \
  "leaving the page with a desktop open asks first"; do
  want desktop-input.spec.ts "$t"
done
for t in "pasting sends the local clipboard to a vnc desktop before the keystroke" \
  "text selected in the desktop reaches the local clipboard" \
  "a copy chord takes the desktop's next text" \
  "where the browser refuses the write, a toast offers the text" \
  "a to-remote target blocks the desktop's text, with a notice" \
  "a from-remote target blocks a paste, with a notice" \
  "an rdp desktop without a clipboard channel says so"; do
  want desktop-clipboard.spec.ts "$t"
done
# Gate 26's test keeps its name, on physical mode.
want desktop-rdp.spec.ts "an rdp desktop opens over V and takes typing as scancodes"
echo ok
