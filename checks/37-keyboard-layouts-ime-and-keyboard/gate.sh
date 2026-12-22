#!/usr/bin/env bash
# Gate 37: Keyboard layouts, IME and keyboard lock. Run with `just gate`. Line types:
# tools/checks/gatelib.sh.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, the new ones included
#   (the e2e suite three times).
# - This gate adds required-test lists, the new golden vectors, and black-box checks with the dev
#   client against the testenvs: the layout an rdp session connects with (the adapter's dev stats),
#   keysyms in a non-US session as Unicode events, and the lock states' synchronize events.
#   FreeRDP's shadow server ignores both kinds of event, and logs each one it ignores: the checks
#   count those lines.
# - It has no measure of its own: the keys' path is gates 26's and 29's, whose key-to-present
#   measures stand.
# - What only real keyboards, browsers and a Windows host show (layouts, AltGr, Cmd, keyboard lock
#   beyond Chromium on Linux) is S5's matrix, on real hardware: gate 42's.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored or skipped. They run in gate 00's
# rust.test, web.unit and e2e checks; these lines stop them from being deleted, renamed or ignored.
check tests.required -- bash "$C0/require-rust-tests.sh" open_keyboard_takes_a_known_layout_only \
  sync_carries_the_lock_states keyboard_layouts_name_their_windows_layouts \
  rdp_open_carries_the_keyboard_layout sync_reaches_the_adapter_from_the_controller_only \
  keyboard_layout_ids_match_the_wire rdp_config_carries_the_session_layout \
  rdp_keysyms_in_a_non_us_session_go_as_unicode rdp_sync_goes_in_order_with_keys vnc_ignores_sync
check web.unit-required -- bash "$C/web-unit-required.sh"
check e2e.required -- bash "$C/e2e-required.sh"

# The input channel's new message has golden vectors (CHANNEL:Type), and the named cases: Open's
# eight layout ids and an unknown one, and Sync's limits.
check swp.vectors -- bash "$C0/vectors-cover.sh" 1:Sync
check swp.cases -- bash "$C/vector-cases.sh"

# Black-box behaviour.
check kb.layouts -- bash "$C/layouts.sh"
check kb.sync -- bash "$C/sync.sh"
