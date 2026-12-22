#!/usr/bin/env bash
# Gate 56: the named web unit tests (node --test) ran and passed, and weren't skipped: a
# commented-out or skipped test doesn't count. Gate 00's require-web-tests.sh reads them from the
# check run's one run of the web unit tests (the setup step `00.web.unit.junit`). A file is named by
# its name, or by its path under web/.
exec bash "$REPO_ROOT/checks/00-walking-skeleton/require-web-tests.sh" \
  "app/src/routes.test.ts: the first-run, users, user and roles routes round-trip, and the admin's need an admin" \
  "app/src/first-run.test.ts: a first-run link's code is read from its fragment, and a typed code is normalized" \
  "app/src/checklist.test.ts: the checklist marks each item done from the server's answers"
