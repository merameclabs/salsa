#!/usr/bin/env bash
# Gate 49: the named web unit tests (node --test) ran and passed, and weren't skipped: a
# commented-out or skipped test doesn't count. Gate 00's require-web-tests.sh reads them from the
# check run's one run of the web unit tests (the setup step `00.web.unit.junit`). A file is named by
# its name, or by its path under web/.
exec bash "$REPO_ROOT/checks/00-walking-skeleton/require-web-tests.sh" \
  "video.test.ts: a bt601-limited stream is decoded as SMPTE 170M at limited range" \
  "video.test.ts: a stream without a color is decoded as BT.709 at full range"
