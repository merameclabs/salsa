#!/usr/bin/env bash
# Gate 32: Vision milestone: one binary, end to end. Run with `just gate`. Line types:
# tools/checks/gatelib.sh.
# - Gate 00 builds the web client, then the release binaries (its web.install and web.build run
#   ahead of the Rust builds, because the binary embeds web/dist), and runs every Rust, web and e2e
#   test.
# - This gate adds the required tests; the release binary alone, from an empty directory, serving
#   its built-in web client (package.sh); the vision demo walked end to end on it, in login mode,
#   from an empty state directory (demo.sh: tools/demo-env.sh's environment and the Playwright walk
#   web/tests/demo/vision.spec.ts, with a scripted MCP agent); the guides (docs.py); and the vision
#   report (report.py). No measure: earlier gates measure every path, and the report quotes them.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test; these
# lines stop them from being deleted, renamed or ignored. The last three are earlier gates' tests
# (an optional web root).
check tests.required -- bash "$C0/require-rust-tests.sh" the_build_embeds_every_regular_file_under_dist \
  the_built_in_web_client_is_served_exactly edge_profile_keeps_out_of_keys sandbox_profiles_follow_the_tables \
  routes_and_security_headers
# Two Playwright tests (the layout floor, and Connected apps following a consent in another tab):
# this line stops them from being deleted or renamed.
check e2e.required -- bash "$C/e2e-required.sh"

# Black-box behaviour.
check package.embedded --timeout 300 -- bash "$C/package.sh"
check demo.walk --timeout 900 -- bash "$C/demo.sh"
check docs.guides -- python3 -I "$C/docs.py"
check vision.report -- python3 -I "$C/report.py"
