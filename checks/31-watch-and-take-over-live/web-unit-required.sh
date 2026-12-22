#!/usr/bin/env bash
# Gate 31: the named web unit tests (node --test) ran and passed, and weren't skipped: a
# commented-out or skipped test doesn't count. Gate 00's require-web-tests.sh reads them from the
# check run's one run of the web unit tests (the setup step `00.web.unit.junit`). A file is named by
# its name, or by its path under web/. The tests named here are the app's (its confirmations and
# Inbox in app/src/confirms/model.test.ts, its lease bar in app/src/workspace/lease.test.ts, its
# watchers line in app/src/workspace/watchers.test.ts).
exec bash "$REPO_ROOT/checks/00-walking-skeleton/require-web-tests.sh" \
  "model.test.ts: live sessions show their target, kind, age and lease, with Watch links for desktops and tty jobs" \
  "lease.test.ts: the lease bar offers what each lease state and role allow" \
  "pointer.test.ts: a remote pointer puts its hotspot at the position, or an arrow's tip"
