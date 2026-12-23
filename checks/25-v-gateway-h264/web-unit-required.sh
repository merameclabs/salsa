#!/usr/bin/env bash
# Gate 25: the named web unit tests (node --test) ran and passed, and weren't skipped: a
# commented-out or skipped test doesn't count. Gate 00's require-web-tests.sh reads them from the
# check run's one run of the web unit tests (the setup step `00.web.unit.junit`). A file is named by
# its name, or by its path under web/.
exec bash "$REPO_ROOT/checks/00-walking-skeleton/require-web-tests.sh" \
  "video.test.ts: a V stream must start with a VideoConfig" \
  "video.test.ts: the first frame after a VideoConfig must be a key frame" \
  "video.test.ts: video frame numbers must increase" \
  "video.test.ts: a scaled picture is drawn over the whole surface" \
  "egress.test.ts: the page asks for V by default" \
  "egress.test.ts: ?egress=rects asks for rects" \
  "egress.test.ts: a browser that can't decode the gateway's video asks for rects"
