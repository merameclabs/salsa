#!/usr/bin/env bash
# Gate 11: Passkeys and serving beyond loopback. Run with `just gate`.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, this gate's passkey
#   tests included. Its rust.deny runs cargo deny with deny.toml's exceptions.
# - This gate adds required-test lists and the dependency guard; black-box checks of the store's
#   upgrade, where salsa serve listens, [tls], and the passkey routes; and, in a private network
#   namespace with extra addresses on lo, Salsa on a "LAN" address and the dialer's salsa rule
#   over interface addresses.
# - It adds a performance limit.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

check toolchain.netns -- bash "$C/toolchain.sh"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test and e2e
# checks; these lines stop them from being deleted, renamed or ignored.
check tests.required -- bash "$C0/require-rust-tests.sh" store_creates_and_migrates_schema \
  passkeys_are_stored_per_user passkey_ceremonies_are_single_use \
  passkey_options_ask_for_a_discoverable_credential passkey_routes_follow_the_session_rules \
  dialer_salsa_rule_covers_interface_addresses config_tls_table edge_loads_the_configured_certificate \
  serve_flags_follow_the_mode dialer_policy_table dialer_reads_the_inventory config_targets_skip_secrets
check e2e.required -- bash "$C/e2e-required.sh"
check deps.webauthn -- bash "$C/deps.sh"

# Black-box behaviour, from the scripts beside this file.
check store.migrate -- bash "$C/store.sh"
check serve.listen -- bash "$C/listen.sh"
check tls.config -- bash "$C/tls.sh"
check serve.lan -- bash "$C/lan.sh"
check dialer.interfaces -- bash "$C/interfaces.sh"
check auth.passkey -- bash "$C/passkey.sh"
check docs.homelab -- bash "$C/docs.sh"

# Performance on the reference machine: opening a session through a "LAN" address, with the
# configured certificate and the dialer's interface read in the path. The earlier gates' limits
# still apply through those gates.
measure lan --timeout 600 -- bash "$C/perf.sh"
metric lan lan_open_p50 .open_ms.p50 le 70 ms "T4: SSH < 0.5 s on a LAN; gate 10's login_open_p50 limit, which measured 25.8 ms"
