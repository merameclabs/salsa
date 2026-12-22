#!/usr/bin/env bash
# Gate 37: the named web unit tests (node --test) ran and passed, and weren't skipped: a
# commented-out or skipped test doesn't count. Gate 00's require-web-tests.sh reads them from the
# check run's one run of the web unit tests (the setup step `00.web.unit.junit`). A file is named by
# its name, or by its path under web/.
exec bash "$REPO_ROOT/checks/00-walking-skeleton/require-web-tests.sh" \
  "layouts.test.ts: each layout's base layer identifies it, and no other" \
  "layouts.test.ts: a map that differs in one compared key, lacks one, or is empty identifies no layout" \
  "layouts.test.ts: the layout ids are the wire's" \
  "keyboard.test.ts: the mode follows the query, then the setting, then the detected layout" \
  "keyboard.test.ts: the first key or pointer event after focus sends the lock states before it" \
  "keyboard.test.ts: a lock key's own events don't send the lock states" \
  "keyfilter.test.ts: on Windows, Control then AltRight within 50 ms is AltGr, and the Control is never sent" \
  "keyfilter.test.ts: on Windows, a Control with nothing after it goes after 100 ms, or before the next key" \
  "keyfilter.test.ts: off Windows, Control goes at once" \
  "keyfilter.test.ts: with Cmd as Ctrl, Meta goes as Control, pressed and released" \
  "keyfilter.test.ts: on an Apple platform, Meta's release first releases the keys pressed under it"
