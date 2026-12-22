#!/usr/bin/env bash
# The browser walk (tools/walk, checks/README.md). Its tests need no browser: the walk's table and capabilities, its
# WebDriver client against a fake driver, and that every test id the walk uses is still in the app
# (its area's paths include web/app/src, so that a renamed test id fails here, not in a later walk).
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"

check unit --timeout 60 -- python3 -m unittest discover -s "$REPO_ROOT/tools/walk" -p 'test_*.py'

# The walk itself, run locally: the steps that take seconds, in the harness's Chromium, against a
# signed-in Salsa of the line's own on free ports (`local`, what `just walk` runs; the driver is
# walk-driver's). A step that no longer finds its element after a change to the app (a test id that
# stayed but moved into a shadow root, a button the shell no longer shows) fails here, before the
# merge, with its screenshot in the line's scratch. About 5 s on a quiet machine, and a browser's
# work: two or three times that beside other browser runs, so its `ceiling` is its own (gates.toml,
# with why it stays before a merge). The whole walk, in Firefox too, is `just walk`.
export SALSA_BIN="$REPO_ROOT/target/release/salsa" SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"
check walk --timeout 180 -- python3 -I "$REPO_ROOT/tools/walk/local" --browser chromium \
  --steps sign_in,ssh,agent --out "$GATE_TMP/walk"

# The whole walk: every step, in Chromium and Firefox, as
# `just walk` runs it. Its eight other steps (copy, paste, the VNC and RDP desktops, full screen,
# the recording, the admin's two pages) are found broken here by main's run of every check, not by whoever walks next. About 30 s on a quiet machine: deep
# (`[deep]` in tools/checks/gates.toml), so a change runs only the quick three above before it merges. A failed
# step leaves its record and screenshot in the line's scratch, as browsers.walk's does.
check walk.all --timeout 600 -- python3 -I "$REPO_ROOT/tools/walk/local" --out "$GATE_TMP/walk-all"
