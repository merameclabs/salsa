#!/usr/bin/env bash
# Gate 39: the named Playwright tests exist, in desktop-hidpi.spec.ts (a Chromium forced to a
# device scale factor of 2) and desktop-resize.spec.ts. Gate 00's e2e check runs them three times.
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
for t in "at device pixel ratio 2 an rdp desktop is asked for in device pixels, at scale 200" \
  "at device pixel ratio 2 the canvas shows each desktop pixel on one device pixel" \
  "at device pixel ratio 2 a click lands on the desktop pixel under it" \
  "at device pixel ratio 2 the cursor is an image-set at 2x with its hot spot in CSS pixels" \
  "a vnc desktop at device pixel ratio 2 keeps one CSS pixel a desktop pixel"; do
  want desktop-hidpi.spec.ts "$t"
done
for t in "the desktop follows the window once a resize ends" \
  "full screen resizes the desktop to the screen, and leaving it resizes it back" \
  "a viewer's page never resizes the session" \
  "a host without display control keeps its size, and typing still works" \
  "a vnc desktop follows the window in CSS pixels once a resize ends" \
  "a vnc session's Resizes are its own, after an rdp one on the same page sent some"; do
  want desktop-resize.spec.ts "$t"
done
# The HiDPI file's tests need a real device scale factor: Playwright's deviceScaleFactor emulation
# leaves devicePixelContentBoxSize at CSS sizes.
f=web/tests/e2e/desktop-hidpi.spec.ts
grep -q -- '--force-device-scale-factor=2' "$f" || fail "$f doesn't launch Chromium with --force-device-scale-factor=2"
grep -Eq 'viewport: *null' "$f" || fail "$f doesn't use viewport: null"
if grep -q 'deviceScaleFactor' "$f"; then fail "$f uses Playwright's deviceScaleFactor emulation"; fi
echo ok
