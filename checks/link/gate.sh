#!/usr/bin/env bash
# The salsa binary's link order (crates/salsa/build.rs, crates/salsa/link/, tools/idle-order): the
# functions the idle server runs laid out together, for 00.perf's idle_pss. Its tests: the key the
# tool writes is the key the linker reads, the order it writes, the linker that runs.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"

check unit --timeout 60 -- python3 -I -m unittest discover -s "$C" -p 'test_*.py'
