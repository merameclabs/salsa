#!/usr/bin/env bash
# Gate 03: terminal fidelity, queries and side-effect policy. Run with
# `just gate`. Gate 00 builds the release binaries and runs every Rust and
# e2e test; this gate adds required-test lists, black-box checks and performance limits.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
DEV="$REPO_ROOT/target/release/salsa-dev"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$DEV"

check toolchain.conformance -- bash -c 'command -v vttest && command -v sz && command -v fzf &&
  test -f "${ESCTEST_DIR:?ESCTEST_DIR is unset}/esctest/esctest.py"'

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test and
# e2e checks; these lines stop them from being deleted, renamed or ignored.
check tests.required -- bash "$C0/require-rust-tests.sh" config_terminal_policy \
  term_queries_answered term_query_split_across_feeds term_xtgettcap_matches_ghostty_terminfo \
  term_decrqcra_checksums term_pinned_modes_stay_off term_appearance_drives_answers \
  term_scanner_agrees_with_engine term_input_encoding_follows_engine_modes term_paste_sanitized \
  term_input_waits_for_at_most_one_feed term_modes_reported_on_change term_mouse_reaches_program \
  term_policy_detects_side_effects term_hyperlink_scheme_allowlist term_clipboard_write_policy \
  term_zmodem_cancelled term_notices_rate_limited term_clipboard_reaches_controller_only \
  term_policy_events_endpoint term_sync_output_holds_diffs term_sync_output_times_out \
  term_gap_marker_marks_skipped_lines term_gap_reported_in_diff term_scroll_skips_beyond_cap
check e2e.required -- bash "$C/e2e-required.sh"

# New protocol messages and fields have golden vectors (CHANNEL:Type).
check swp.vectors -- bash "$C0/vectors-cover.sh" --min-total 127 --min-invalid 57 \
  0:Open 3:Appearance 3:Mouse 3:Focus 3:Modes 3:Notice 3:Clipboard
check swp.vector-fields -- bash "$C/vector-fields.sh"

# Black-box behaviour.
check term.queries -- bash "$C/queries.sh"
check term.input -- bash "$C/input.sh"
check term.policy -- bash "$C/policy.sh"
check term.vttest --timeout 600 -- bash "$C/vttest.sh"
check term.esctest --timeout 900 -- bash "$C/esctest.sh"

# Performance on the reference machine.
measure queries --timeout 600 -- bash "$C/query-perf.sh"
metric queries query_gateway_p99 .gateway_ms.p99 le 1.0 ms "card: every listed query answered in < 1 ms"
metric queries query_rtt_p95 .rtt_ms.p95 le 3.0 ms "answered locally, faster than a client round trip"
metric queries queries_unanswered .unanswered le 0 count "every query the engine parses is answered"

