#!/usr/bin/env bash
# Gate 53: the named web unit tests (node --test) ran and passed, and weren't skipped: a
# commented-out or skipped test doesn't count. Gate 00's require-web-tests.sh reads them from the
# check run's one run of the web unit tests (the setup step `00.web.unit.junit`). A file is named by
# its name, or by its path under web/.
exec bash "$REPO_ROOT/checks/00-walking-skeleton/require-web-tests.sh" \
  "app/src/routes.test.ts: each route matches its paths, and anything else under /app/ is not found" \
  "app/src/routes.test.ts: a return_to is a path under /app/, and anything else is refused" \
  "app/src/messages/messages.test.ts: every message's placeholders are filled, and plurals follow Intl.PluralRules" \
  "app/src/tickets.test.ts: the app's ticket source launches with the browser's key, in one request, and maps each failure to its TicketError code" \
  "packages/api/src/index.test.ts: problem details and the envelope both become an ApiError, and query parameters are encoded"
