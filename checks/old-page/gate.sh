#!/usr/bin/env bash
# The old page's tests, listed (checks/README.md): each spec file of the old page and its tests in
# old-page-tests.txt, and the moves of those files to the app. Its areas are those of the old page's spec files, and the e2e suite's shared setup.
# areas: app desktop embed identity jobs mcp policy recording terminal transport e2e-all
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"

# Every listed test is in the suite (Playwright's list), none skipped, and no file marked moved
# opens the old page (its hook, its test ids, a server's root for a goto).
check tests.listed -- python3 -I "$C/old-page-tests.py"

# The check's own tests: what makes it fail (a gone or skipped test, a moved file on the old page,
# no list), on a list and a suite of their own.
check unit --timeout 60 -- python3 -I -m unittest discover -s "$C" -p 'test_*.py'
