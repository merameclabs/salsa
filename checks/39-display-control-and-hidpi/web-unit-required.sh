#!/usr/bin/env bash
# Gate 39: the named web unit tests (node --test) ran and passed, and weren't skipped: a
# commented-out or skipped test doesn't count. Gate 00's require-web-tests.sh reads them from the
# check run's one run of the web unit tests (the setup step `00.web.unit.junit`). A file is named by
# its name, or by its path under web/.
exec bash "$REPO_ROOT/checks/00-walking-skeleton/require-web-tests.sh" \
  "desktop-size.test.ts: the request is the box's device pixels, its width even, with the scale of desktop pixels per CSS pixel" \
  "desktop-size.test.ts: a box over 3840 × 2160 device pixels is asked for at that area, and shown scaled" \
  "desktop-size.test.ts: each side stays within 200–8192, and the scale within 100–500" \
  "resize.test.ts: a request goes once the box has held its size for 250 ms" \
  "resize.test.ts: a change of device pixel ratio asks again" \
  "resize.test.ts: nothing goes for the size last asked for, or while the page doesn't own the desktop's size" \
  "cursor.test.ts: a cursor at scale 2 is an image-set at 2x with its hot spot in CSS pixels" \
  "cursor.test.ts: at scale 1 a cursor is a url with its hot spot, as before" \
  "cursor.test.ts: a cursor over 128 CSS pixels is the default arrow"
