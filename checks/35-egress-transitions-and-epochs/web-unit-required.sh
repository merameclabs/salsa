#!/usr/bin/env bash
# Gate 35: the named web unit test (node --test) ran and passed, and wasn't skipped: a commented-out
# or skipped test doesn't count. Gate 00's require-web-tests.sh reads them from the check run's one
# run of the web unit tests (the setup step `00.web.unit.junit`). A file is named by its name, or by
# its path under web/. Some suites need the WASM codecs that gate 00's web.build makes
# (web/packages/client/src/display/codecs/).
exec bash "$REPO_ROOT/checks/00-walking-skeleton/require-web-tests.sh" \
  "connection.test.ts: display_seq restarts where a passthrough stream begins and counts on across a later Epoch"
