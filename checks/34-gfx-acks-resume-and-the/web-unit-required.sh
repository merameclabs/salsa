#!/usr/bin/env bash
# Gate 34: the named web unit tests (node --test) ran and passed, and weren't skipped: a
# commented-out or skipped test doesn't count. Gate 00's require-web-tests.sh reads them from the
# check run's one run of the web unit tests (the setup step `00.web.unit.junit`). A file is named by
# its name, or by its path under web/. Some suites need the WASM codecs that gate 00's web.build
# makes (web/packages/client/src/display/codecs/).
exec bash "$REPO_ROOT/checks/00-walking-skeleton/require-web-tests.sh" \
  "lifecycle.test.ts: hidden stops presenting, and away follows after the grace" \
  "lifecycle.test.ts: visible again sends visible and presents at once" \
  "lifecycle.test.ts: a reclaimed decoder or a lost context sends Lost once" \
  "fast-forward.test.ts: a FrameEnd with a later FrameEnd waiting behind it isn't presented" \
  "connection.test.ts: a resume carries display_seq, and Resumed's echo continues the stream" \
  "connection.test.ts: Received follows each FrameEnd of a layout epoch, and Visibility each change"
