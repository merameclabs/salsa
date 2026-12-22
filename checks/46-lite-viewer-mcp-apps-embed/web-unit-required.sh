#!/usr/bin/env bash
# Gate 46: the named web unit tests (node --test) ran and passed, and weren't skipped: a
# commented-out or skipped test doesn't count. Gate 00's require-web-tests.sh reads them from the
# check run's one run of the web unit tests (the setup step `00.web.unit.junit`). A file is named by
# its name, or by its path under web/.
# live-view/connection.test.ts isn't net/connection.test.ts: those files are named by their path.
# The old page's web/src tests named here moved to the app's, under the same
# titles (its confirmations and Inbox in app/src/confirms/model.test.ts, its lease bar in
# app/src/workspace/lease.test.ts, its watchers line in app/src/workspace/watchers.test.ts).
exec bash "$REPO_ROOT/checks/00-walking-skeleton/require-web-tests.sh" \
  "src/live-view/bridge.test.ts: the bridge takes messages only from its parent, and pins the origin that answered" \
  "src/live-view/bridge.test.ts: the bridge initializes, then takes the tool's input and result, and answers teardown" \
  "src/live-view/connection.test.ts: the live view proves its key and joins with v, or stills without VideoDecoder" \
  "src/live-view/view.test.ts: the request's reason is shown as text under the agent's label" \
  "src/live-view/view.test.ts: the status follows the lease, and the picture is hidden while a person is in control" \
  "app/src/confirms/model.test.ts: a session's request shows its kind and reason as text, and the title counts pending requests" \
  "app/src/workspace/lease.test.ts: the lease bar shows the agent's request"
