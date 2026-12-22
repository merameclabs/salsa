#!/usr/bin/env bash
# app.overflow: web/tests/e2e/app-overflow.spec.ts, once, for every change to the app (the `app` area),
# not only one that edits it (e2e.changed): no route scrolls sideways or overflows at 1280 or 768.
# A layout's change breaks pages whose own spec files it doesn't touch, and before this the whole
# suite (main's run of it) was the first to see it.
#
# Playwright's output (a failed test's error context and trace) goes to the line's scratch, which
# gate-line.sh keeps on the disk when the line fails. It runs as a line of the gate (under the
# machine's lock when there is one, GATE_TURN_HELD), on this run's release build, which gate.sh's SALSA_BIN names.
set -euo pipefail
cd "${REPO_ROOT:?}"
npm --prefix web run e2e -- tests/e2e/app-overflow.spec.ts --repeat-each=1 --retries=0 --forbid-only --workers=3 \
  --output="${GATE_TMP:?}/e2e"
