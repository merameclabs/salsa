#!/usr/bin/env bash
# Gate 45: the named web unit tests (node --test) ran and passed, and weren't skipped: a
# commented-out or skipped test doesn't count. Gate 00's require-web-tests.sh reads them from the
# check run's one run of the web unit tests (the setup step `00.web.unit.junit`). A file is named by
# its name, or by its path under web/.
# The old page's web/src tests named here moved to the app's, under the same
# titles (its confirmations and Inbox in app/src/confirms/model.test.ts, its lease bar in
# app/src/workspace/lease.test.ts, its watchers line in app/src/workspace/watchers.test.ts).
exec bash "$REPO_ROOT/checks/00-walking-skeleton/require-web-tests.sh" \
  "video.test.ts: a still may come first, and a still ends the video stream until the next VideoConfig" \
  "video.test.ts: a stills attachment refuses video" \
  "video.test.ts: a still is drawn over the whole surface" \
  "watchers.test.ts: the watchers line names everyone, marks control and you, and hides when alone" \
  "watchers.test.ts: the banner names a new watcher, never you or those already there"
