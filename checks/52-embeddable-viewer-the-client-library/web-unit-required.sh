#!/usr/bin/env bash
# Gate 52: the named web unit tests (node --test) ran and passed, and weren't skipped: a
# commented-out or skipped test doesn't count. Gate 00's require-web-tests.sh reads them from the
# check run's one run of the web unit tests (the setup step `00.web.unit.junit`). A file is named
# by its name, or by its path under web/.
exec bash "$REPO_ROOT/checks/00-walking-skeleton/require-web-tests.sh" \
  "packages/client/src/net/connection.test.ts: each attachment asks the ticket source, and a resume after a drop asks again" \
  "packages/client/src/net/connection.test.ts: a ticket source's TicketError code is the session's error, and a ticket without a wss url is refused" \
  "packages/client/src/trusted-types.test.ts: a script url is allowed only on the document's origin and under the assets base" \
  "packages/client/src/chord.test.ts: a chord is modifiers and one key, and an unknown name is a RangeError"
