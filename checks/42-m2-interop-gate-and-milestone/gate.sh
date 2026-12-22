#!/usr/bin/env bash
# Gate 42: M2 interop gate and milestone review. Run with `just gate`. Line types:
# tools/checks/gatelib.sh.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, the new ones
#   included (the e2e suite three times).
# - This gate adds required-test lists, and black-box checks: `[rdp] epochs` with the patched
#   shadow server, the probe's S1 records, the real hosts' fixtures through salsa frame and
#   FreeRDP's oracle, and the lab's records and the M2 report. The matrix's runner and its own
#   checks are the lab's tooling, which isn't in this repository.
# - No measure: the lab's numbers are in docs/reports/; earlier gates measure every path on the
#   reference machine.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored or skipped. They run in gate 00's
# rust.test and e2e checks; these lines stop them from being deleted, renamed or ignored.
check tests.required -- bash "$C0/require-rust-tests.sh" \
  scaled_output_at_the_surfaces_size_maps_the_surface \
  scaled_output_to_another_size_is_unsupported \
  rdp_epochs_is_off_by_default_and_takes_in_channel \
  no_epoch_is_forced_when_epochs_are_off \
  window_probe_holds_acks_then_sends_them_all \
  readvertise_as_another_profile_checks_its_confirm_by_that_profile \
  avc444_payloads_are_counted_by_their_lc \
  sps_poc_types_are_counted \
  host_fixtures_replay_to_their_recorded_pictures
check e2e.required -- bash "$C/e2e-required.sh"

# Black-box behaviour.
check s1.epochs -- bash "$C/epochs.sh"
check s1.probe -- bash "$C/probe-s1.sh"
check s1.fixtures -- python3 -I "$C/fixtures.py"
check m2.records -- python3 -I "$C/records.py"
check m2.report -- python3 -I "$C/report.py"
check m2.docs-agree -- python3 -I "$C/docs-agree.py"
