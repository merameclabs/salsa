#!/usr/bin/env bash
# Gate 14: SSH certificates and host trust. Run with `just gate`.
# - Gate 00 builds the release binaries and runs every Rust test, this gate's included.
# - This gate adds:
#   - required-test lists, and the keys crate's dependency rules;
#   - black-box checks of the CA's store, the keys process, what the certificates hold on the target,
#     host-bound principals, time-compressed renewal, host trust, the end of static keys, and where
#     keys may appear;
#   - a memory limit on the keys process.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test; these
# lines stop them from being deleted, renamed or ignored. The last eight are earlier gates' tests
# that certificates changed.
check tests.required -- bash "$C0/require-rust-tests.sh" file_key_store_creates_and_checks_keys \
  user_certificates_follow_the_template keys_service_answers_over_its_channel host_trust_checks_pins_and_cas \
  certificate_renewal_schedule certificate_requests_keep_the_session_key config_ssh_table \
  renewed_certificates_authenticate certificate_extensions_are_enforced \
  config_rejects_unknown_keys ssh_session_lifecycle ssh_host_key_mismatch_refuses_before_auth ssh_key_has_no_debug \
  inventory_validates_targets inventory_provisions_dev_targets dialer_reads_the_inventory \
  store_creates_and_migrates_schema
check keys.deps -- bash "$C/deps.sh"

# Black-box behaviour, from the scripts beside this file.
check keys.store -- bash "$C/store.sh"
check keys.process -- bash "$C/process.sh"
check certs.contents -- bash "$C/certs.sh"
check certs.hostbound -- bash "$C/hostbound.sh"
check certs.renewal -- bash "$C/renewal.sh"
check host.trust -- bash "$C/hosttrust.sh"
check static.gone -- bash "$C/static.sh"
check keys.hygiene -- bash "$C/hygiene.sh"

# Performance on the reference machine: the keys process, per node.
measure keys --timeout 300 -- bash "$C/perf.sh"
metric keys keys_rss .keys_rss_mb le 16 MB "none: per node, not per session; VmRSS, since the keys process isn't dumpable (the idle dialer has 7.1 MB RSS and 2.7 MB PSS)"
