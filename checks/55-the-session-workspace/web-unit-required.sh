#!/usr/bin/env bash
# Gate 55: the named web unit tests (node --test) ran and passed, and weren't skipped: a
# commented-out or skipped test doesn't count. Gate 00's require-web-tests.sh reads them from the
# check run's one run of the web unit tests (the setup step `00.web.unit.junit`). A file is named by
# its name, or by its path under web/.
exec bash "$REPO_ROOT/checks/00-walking-skeleton/require-web-tests.sh" \
  "app/src/workspace/model.test.ts: a target's tab and a join's tab are opened, selected and closed, and closing selects a neighbour" \
  "app/src/workspace/model.test.ts: the workspace holds at most eight sessions" \
  "app/src/workspace/chord.test.ts: a key event makes a chord only by the grammar the server checks" \
  "app/src/workspace/chord.test.ts: a chord's label names its keys as a person reads them" \
  "app/src/workspace/notices.test.ts: every notice the old page named has its words, and an unknown one a fallback" \
  "app/src/routes.test.ts: the session, join and preferences routes round-trip, and a join needs its kind" \
  "packages/client/src/escape.test.ts: an escape chord matches its modifiers exactly and its key by code, and a bad one is a RangeError" \
  "packages/client/src/watchers.test.ts: a watchers detail lists the participants and names those who started watching"
