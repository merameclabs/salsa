#!/usr/bin/env bash
# Gate 29: the named web unit tests (node --test) ran and passed, and weren't skipped: a
# commented-out or skipped test doesn't count. Gate 00's require-web-tests.sh reads them from the
# check run's one run of the web unit tests (the setup step `00.web.unit.junit`). A file is named by
# its name, or by its path under web/.
exec bash "$REPO_ROOT/checks/00-walking-skeleton/require-web-tests.sh" \
  "compose.test.ts: a composing keydown sends nothing and its text comes at compositionend" \
  "compose.test.ts: an input event's text is sent once, as keysym pairs by code point" \
  "compose.test.ts: a paste chord's key waits for the paste event and goes after the clipboard text" \
  "compose.test.ts: a paste chord with no paste event still sends its key, once" \
  "compose.test.ts: the escape chord sends no Enter and releases what is held" \
  "clipboard.test.ts: a copy chord's promise resolves with the next remote text" \
  "clipboard.test.ts: a copy chord with no remote text rejects after 2 s and writes nothing" \
  "clipboard.test.ts: remote text with no copy chord is written directly, and a refused write shows the toast" \
  "clipboard.test.ts: the toast's button writes the newest text" \
  "keysym.test.ts: text maps to keysym presses and releases by code point"
