#!/usr/bin/env bash
# Gate 41: the named web unit tests (node --test) ran and passed, and weren't skipped: a
# commented-out or skipped test doesn't count. Gate 00's require-web-tests.sh reads them from the
# check run's one run of the web unit tests (the setup step `00.web.unit.junit`). A file is named by
# its name, or by its path under web/.
exec bash "$REPO_ROOT/checks/00-walking-skeleton/require-web-tests.sh" \
  "records.test.ts: the records stream reads in chunks split anywhere" \
  "records.test.ts: a stream without its end is truncated, and bytes after the end are invalid" \
  "records.test.ts: a bad summary or record head is invalid_records" \
  "playback.test.ts: a seek behind the position, or past an Epoch, asks again; one ahead within the epoch goes on" \
  "playback.test.ts: a seek feeds the display records up to the newest FrameEnd at or before it" \
  "playback.test.ts: display records after a lost record wait for the next Epoch" \
  "playback.test.ts: the pointer and the cursor at a time are the newest records at or before it" \
  "playback.test.ts: a Layout without WebGL2 and the WASM codecs, or H.264 without a decoder, is unsupported" \
  "timeline.test.ts: timeline rows show the time, the call, its tool and status, and the marks"
