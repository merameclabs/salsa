#!/usr/bin/env bash
# The crates' graph, where it costs every build: what an edit in the edge has to wait for. A change
# to a crate's manifest runs it, in two seconds.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"

# No crate that salsa-dev's library is built from has a dependency of any kind on salsa-dev (its
# tests take salsa-devkit instead), and salsa-devkit's tree has no salsa-edge.
check dev-deps -- bash "$C/dev-deps.sh"

# A test that a doc names by its crate (`cargo test -p CRATE … NAME`, `CRATE`'s `NAME`) is in that
# crate: moved to another, cargo would run none and pass.
check named-tests -- python3 -I "$C/named-tests.py"

# One build of each crate, whatever packages a cargo command names: crates/salsa-workspace-hack is
# up to date, and every crate outside the workspace has the same features in each member's build
# as in the workspace's (hack.py says what it cost before).
check hack --timeout 120 -- python3 -I "$C/hack.py"
