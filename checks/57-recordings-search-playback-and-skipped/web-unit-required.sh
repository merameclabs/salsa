#!/usr/bin/env bash
# Gate 57: the named web unit tests (node --test) ran and passed, and weren't skipped: a
# commented-out or skipped test doesn't count. Gate 00's require-web-tests.sh reads them from the
# check run's one run of the web unit tests (the setup step `00.web.unit.junit`). A file is named by
# its name, or by its path under web/.
exec bash "$REPO_ROOT/checks/00-walking-skeleton/require-web-tests.sh" \
  "app/src/routes.test.ts: the recordings and recording routes round-trip with their filters" \
  "app/src/recordings.test.ts: a recordings filter becomes the list's query, its days local midnights" \
  "packages/client/src/gaps.test.ts: a marker line's gap is found by its place among the markers, and one whose count differs finds none" \
  "packages/api/src/index.test.ts: a binary operation answers its response unread, and its failure as an ApiError"
