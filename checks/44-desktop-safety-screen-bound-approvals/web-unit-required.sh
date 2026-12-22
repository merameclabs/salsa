#!/usr/bin/env bash
# Gate 44: the named web unit tests (node --test) ran and passed, and weren't skipped: a
# commented-out or skipped test doesn't count. Gate 00's require-web-tests.sh reads them from the
# check run's one run of the web unit tests (the setup step `00.web.unit.junit`). A file is named by
# its name, or by its path under web/.
# The old page's web/src tests named here moved to the app's, under the same
# titles (its confirmations and Inbox in app/src/confirms/model.test.ts, its lease bar in
# app/src/workspace/lease.test.ts, its watchers line in app/src/workspace/watchers.test.ts).
exec bash "$REPO_ROOT/checks/00-walking-skeleton/require-web-tests.sh" \
  "model.test.ts: an approval's screen marks each target where it acts" \
  "model.test.ts: an approval that binds the whole screen says so" \
  "model.test.ts: the model's safety checks are shown as its text"
