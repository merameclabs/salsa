#!/usr/bin/env bash
# Gate 29: Keyboard and clipboard basics. Run with `just gate`. Line types: tools/checks/gatelib.sh.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, the new ones included
#   (the e2e suite three times).
# - This gate adds required-test lists, the clipboard channel's golden vectors, and black-box
#   checks with the dev client against the testenvs: a target's clipboard policy through the CLI
#   and the config; typing through the gateway (Unicode keysyms on VNC, translated mode on RDP);
#   and the clipboard both ways on VNC under each policy, with its audit entries and nothing of
#   its text in a log.
# - It has no measure of its own: docs/PLAN.md names no target for a clipboard transfer, and one
#   through the vnc testenv would mostly time x11vnc and xclip.
# - FreeRDP's shadow server has no clipboard channel and ignores Unicode key events: RDP's side of
#   both is held by tests against IronRDP's own server half.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored or skipped. They run in gate 00's
# rust.test, web.unit and e2e checks; these lines stop them from being deleted, renamed or ignored.
check tests.required -- bash "$C0/require-rust-tests.sh" clipboard_text_roundtrip_and_limits \
  store_migrates_v10_targets_to_clipboard_both target_clipboard_flags_are_for_desktop_targets \
  clipboard_channel_is_open_for_desktop_sessions_only clipboard_policy_decides_each_direction \
  clipboard_size_and_rate_are_enforced clipboard_goes_to_the_controller_only \
  clipboard_transfers_are_audited_without_their_text vnc_cut_text_crosses_both_ways_as_latin1 \
  vnc_drops_echoed_and_repeated_cut_text rdp_keysyms_translate_to_us_scancodes_or_unicode \
  rdp_unicode_events_carry_utf16_units rdp_translated_keys_release_and_repeat \
  cliprdr_text_crosses_both_ways cliprdr_holds_keys_until_the_format_list_is_confirmed \
  cliprdr_is_absent_when_policy_is_off cliprdr_declines_files_and_other_formats \
  rdp_input_reaches_the_target_and_is_released \
  cliprdr_a_second_paste_waits_behind_the_first_paste_keys \
  a_message_is_encoded_in_one_allocation_of_its_exact_size
check web.unit-required -- bash "$C/web-unit-required.sh"
check e2e.required -- bash "$C/e2e-required.sh"

# The clipboard channel's message has golden vectors (CHANNEL:Type), and its named cases.
check swp.vectors -- bash "$C0/vectors-cover.sh" 6:Text
check swp.cases -- bash "$C/vector-cases.sh"

# Black-box behaviour.
check kc.deps -- bash "$C/deps.sh"
check kc.targets -- bash "$C/targets.sh"
check kc.keyboard -- bash "$C/keyboard.sh"
check kc.clipboard -- bash "$C/clipboard.sh"
