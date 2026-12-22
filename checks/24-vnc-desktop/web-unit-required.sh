#!/usr/bin/env bash
# Gate 24: the named web unit tests (node --test) ran and passed, and weren't skipped: a
# commented-out or skipped test doesn't count. Gate 00's require-web-tests.sh reads them from the
# check run's one run of the web unit tests (the setup step `00.web.unit.junit`). A file is named by
# its name, or by its path under web/.
exec bash "$REPO_ROOT/checks/00-walking-skeleton/require-web-tests.sh" \
  "keysym.test.ts: printable keys map to Latin-1 or Unicode keysyms" \
  "keysym.test.ts: named keys and modifiers map to X keysyms" \
  "keysym.test.ts: a release sends the keysym its press sent" \
  "keysym.test.ts: dead keys and composition send nothing" \
  "display-model.test.ts: tiles compose into the surface and present once per FrameEnd" \
  "display-model.test.ts: SurfaceToSurface copies overlapping rects as a copy would" \
  "display-model.test.ts: a rect outside its surface is invalid" \
  "display-model.test.ts: a payload that doesn't decompress to its rect is invalid" \
  "display-model.test.ts: an Epoch drops the surfaces and keeps the last frame shown" \
  "pointer.test.ts: motion is coalesced to one Pointer per 4 ms" \
  "pointer.test.ts: buttons and wheel notches are sent at once, with their position" \
  "pointer.test.ts: wheel deltas accumulate, 50 px a notch"
