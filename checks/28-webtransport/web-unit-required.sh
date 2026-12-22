#!/usr/bin/env bash
# Gate 28: the named web unit tests (node --test) ran and passed, and weren't skipped: a
# commented-out or skipped test doesn't count. Gate 00's require-web-tests.sh reads them from the
# check run's one run of the web unit tests (the setup step `00.web.unit.junit`). A file is named by
# its name, or by its path under web/.
exec bash "$REPO_ROOT/checks/00-walking-skeleton/require-web-tests.sh" \
  "transport.test.ts: the race prefers WebTransport and never opens WSS when it is ready in time" \
  "transport.test.ts: WSS starts 250 ms after WebTransport, and the first to be ready wins" \
  "transport.test.ts: a WebTransport that fails before 250 ms starts WSS at once" \
  "transport.test.ts: the loser of the race is closed without a frame" \
  "transport.test.ts: ?transport=wss never opens a WebTransport, and ?transport=webtransport never falls back" \
  "transport.test.ts: without certificate hashes or the WebTransport API the page uses WSS" \
  "transport.test.ts: a WebTransport whose reliability isn't supports-unreliable counts as failed" \
  "transport.test.ts: frames split across stream chunks reassemble, and a stream that ends inside a frame is an error" \
  "connection.test.ts: over WebTransport, bulk frames wait for the attachment and are dropped after Closed"
