#!/usr/bin/env bash
# Gate 36: the named web unit tests (node --test) ran and passed, and weren't skipped: a
# commented-out or skipped test doesn't count. Gate 00's require-web-tests.sh reads them from the
# check run's one run of the web unit tests (the setup step `00.web.unit.junit`). A file is named by
# its name, or by its path under web/. Some suites need the WASM codecs that gate 00's web.build
# makes (web/packages/client/src/display/codecs/).
exec bash "$REPO_ROOT/checks/00-walking-skeleton/require-web-tests.sh" \
  "h264.test.ts: an AVC444 payload's views go to its surface's one decoder in stream order, and only the main view is drawn" \
  "h264.test.ts: a surface's decoder is configured from its SPS, for low latency, in the gateway's colour space" \
  "h264.test.ts: a view with no picture within a second loses the picture" \
  "h264.test.ts: an Epoch, a DeleteSurface and a new attachment close the decoders, and a continuing resume keeps them" \
  "codecs.test.ts: avc_views gives each view's regions, key flag, codec and picture size"
