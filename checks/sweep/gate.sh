#!/usr/bin/env bash
# What keeps a checkout's target/ in bounds (tools/sweep, checks/README.md): its own tests,
# on a made-up target/, and on one that cargo builds of a workspace of two crates (its rule reads
# cargo's fingerprints, so a toolchain whose cargo writes them otherwise fails here: flake.lock
# runs every check).
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"

# Four at a time (tools/checks/unittest_jobs.py): the test on cargo's own output is 2 to 4 s of
# the tiny builds it waits for, and the others run beside it.
check unit --timeout 120 -- python3 -I "$REPO_ROOT/tools/checks/unittest_jobs.py" --jobs 4 "$REPO_ROOT/tools/sweep" 'test_*.py'
