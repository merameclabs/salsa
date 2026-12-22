#!/usr/bin/env bash
# Gate 38: the named web unit tests (node --test) ran and passed, and weren't skipped: a
# commented-out or skipped test doesn't count. Gate 00's require-web-tests.sh reads them from the
# check run's one run of the web unit tests (the setup step `00.web.unit.junit`). A file is named by
# its name, or by its path under web/.
exec bash "$REPO_ROOT/checks/00-walking-skeleton/require-web-tests.sh" \
  "jitter.test.ts: it buffers to the target before it plays, and again after an underrun" \
  "jitter.test.ts: the target follows the arrival jitter between its floor and 250 ms" \
  "jitter.test.ts: a backlog over the target is trimmed in whole frames" \
  "jitter.test.ts: a gap plays as 20 ms of silence in its place" \
  "jitter.test.ts: an onset is the first loud sample after 100 ms of quiet, and the frequency counts upward zero crossings" \
  "receive.test.ts: a lost frame is rebuilt from the next frame's red copy" \
  "receive.test.ts: late and duplicate frames are dropped, and each attachment starts afresh" \
  "receive.test.ts: the delay goes after the first frame, then on a 10 ms change, at most once a second" \
  "transport.test.ts: datagrams use createWritable where it exists, else writable" \
  "transport.test.ts: a datagram over 1000 bytes or the session's limit is not sent" \
  "connection.test.ts: motion goes as a datagram and presses on the stream, every Pointer numbered from 1" \
  "connection.test.ts: over WSS every Pointer goes on the stream, numbered" \
  "codec.test.ts: a datagram holds exactly one whole frame"
