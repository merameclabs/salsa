#!/usr/bin/env bash
# Gate 26: the named web unit tests (node --test) ran and passed, and weren't skipped: a
# commented-out or skipped test doesn't count. Gate 00's require-web-tests.sh reads them from the
# check run's one run of the web unit tests (the setup step `00.web.unit.junit`). A file is named by
# its name, or by its path under web/.
exec bash "$REPO_ROOT/checks/00-walking-skeleton/require-web-tests.sh" \
  "scancode.test.ts: KeyboardEvent.code maps to set-1 scancodes" \
  "scancode.test.ts: a code with no scancode sends nothing" \
  "scancode.test.ts: held scancodes are released newest first" \
  "desktop-size.test.ts: an rdp open asks for the panel's size, even and clamped"
