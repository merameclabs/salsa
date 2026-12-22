#!/usr/bin/env bash
# Gate 33: the named web unit tests (node --test) ran and passed, and weren't skipped: a
# commented-out or skipped test doesn't count. Gate 00's require-web-tests.sh reads them from the
# check run's one run of the web unit tests (the setup step `00.web.unit.junit`). A file is named by
# its name, or by its path under web/. Some suites need the WASM codecs that gate 00's web.build
# makes (web/packages/client/src/display/codecs/).
exec bash "$REPO_ROOT/checks/00-walking-skeleton/require-web-tests.sh" \
  "layout.test.ts: a layout epoch's rules hold before anything is drawn" \
  "layout.test.ts: fills, copies and the cache become compositor operations in order" \
  "layout.test.ts: a Layout resizes the output and keeps the surfaces, the cache and their places" \
  "layout.test.ts: an Epoch resets everything" \
  "codecs.test.ts: the WASM codecs decode Windows' ClearCodec payloads as salsa frame does" \
  "codecs.test.ts: a Progressive payload split across three decoders gives one decoder's tiles" \
  "egress.test.ts: an rdp open asks for passthrough in desktop mode, and ?egress= overrides it"
