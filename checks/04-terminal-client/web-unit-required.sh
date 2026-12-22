#!/usr/bin/env bash
# Gate 04: the gate's named web unit tests (node --test) ran and passed, and weren't skipped: a
# commented-out or skipped test doesn't count. Gate 00's require-web-tests.sh reads them from the
# check run's one run of the web unit tests (the setup step `00.web.unit.junit`). A file is named by
# its name, or by its path under web/.
exec bash "$REPO_ROOT/checks/00-walking-skeleton/require-web-tests.sh" \
  "emulator.test.ts: wasm config colours are exact, black included" \
  "typeahead.test.ts: predicts printable keys at the end of the line" \
  "typeahead.test.ts: shows predictions only after one from their epoch is confirmed" \
  "typeahead.test.ts: a wrong shown prediction rolls back and starts a new epoch" \
  "typeahead.test.ts: a wrong tentative prediction is dropped quietly" \
  "typeahead.test.ts: makes no prediction until an unpredicted key is acknowledged" \
  "typeahead.test.ts: scrolls, full diffs and reconnects drop predictions" \
  "typeahead.test.ts: srtt triggers display above 30 ms and underline above 80 ms, with hysteresis" \
  "typeahead.test.ts: expired predictions are dropped" \
  "screen-reader.test.ts: announces only what changed on a row" \
  "screen-reader.test.ts: does not announce echoed typing" \
  "screen-reader.test.ts: caps an announcement at 2000 characters"
