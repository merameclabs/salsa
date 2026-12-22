#!/usr/bin/env bash
# What the checks that read the store's schema version compare it with: tools/checks/schema_version.py,
# which reads it from crates/salsa-control/src/store.rs and the migrations' SQL beside it (its one
# source), and refuses a store.rs it can't read it from. Its own tests.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"

check helper --timeout 60 -- python3 -m unittest discover -s "$REPO_ROOT/tools/checks" -p 'test_schema_version.py'
