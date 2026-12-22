#!/usr/bin/env bash
# The walk's driver (tools/walk/driver.mjs): a WebDriver server over the harness's Chromium and
# Firefox, driven here by the walk's own client and its own page scripts (FIND, DEEP, a click, a
# fill, a choice) on a page with Salsa's kind of CSP whose pieces are in shadow roots. Its area is
# the walk's own files: a change to the app doesn't run it (that runs browsers.walk, the walk on
# the app). A browser a line: each is seconds.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
T="$REPO_ROOT/tools/walk/driver_test.py"

check chromium --timeout 120 -- python3 -I "$T" Chromium Process
check firefox --timeout 120 -- python3 -I "$T" Firefox
