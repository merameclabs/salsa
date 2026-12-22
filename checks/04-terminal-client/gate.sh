#!/usr/bin/env bash
# Gate 04: terminal client — typeahead, screen reader and the S4 decision. Run with
# `just gate`. Gate 00 builds the release binaries and runs every Rust, web
# and e2e test; this gate adds required-test lists, black-box checks and performance limits.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
DEV="$REPO_ROOT/target/release/salsa-dev"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$DEV"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test,
# web.unit and e2e checks; these lines stop them from being deleted, renamed or ignored.
check tests.required -- bash "$C0/require-rust-tests.sh" swp_dev_latency_param \
  serve_dev_latency_delays_messages term_echo_ack_after_echo_delay \
  term_echo_ack_sent_without_screen_change term_echo_ack_controller_only term_echo_ack_needs_seq \
  term_echo_ack_reaches_controller term_osc_colors_resolved_in_snapshot term_colors_sent_on_change \
  term_fuzz_stream_covers_constructs fuzz_case_is_deterministic fuzz_self_test_corrupts_each_kind
check e2e.required -- bash "$C/e2e-required.sh"
check web.unit-required -- bash "$C/web-unit-required.sh"

# The new fields have golden vectors.
check swp.vectors -- bash "$C0/vectors-cover.sh" --min-total 145 --min-invalid 69 \
  3:Key 3:Paste 3:Diff
check swp.vector-fields -- bash "$C/vector-fields.sh"

# Black-box behaviour.
check edge.dev-latency -- bash "$C/latency.sh"
check term.echo-ack -- bash "$C/echo-ack.sh"
check term.colors -- bash "$C/colors.sh"

# S4: differential fuzzing against ghostty-web's own WASM terminal.
measure fuzz --timeout 900 -- bash "$C/fuzz.sh"
metric fuzz fuzz_cases .main.cases ge 100000 cases "S4: at least 10^5 seeded cases"
metric fuzz fuzz_divergent_cases .main.divergent_cases le 0 cases "S4: zero divergence under fuzzing"
metric fuzz fuzz_crashes .main.crashes le 0 cases "S4: ghostty-web never throws"
metric fuzz fuzz_subset_violations .main.subset_violations le 0 diffs "every diff stays in the restricted subset"
metric fuzz fuzz_self_test_missed '.self_test.cases - .self_test.divergent_cases' le 0 cases \
  "the comparator catches every corrupted case"
metric fuzz fuzz_self_test_kinds \
  '[.self_test.by_kind | (.text, .width, .fg, .bg, .flags, .link) | select(. > 0)] | length' \
  ge 6 kinds "the comparator catches each kind"
metric fuzz fuzz_2027_divergent_cases .mode2027.divergent_cases ge 0 cases \
  "evidence only: mode 2027 stays pinned off"
# After the fuzz measurement: the report's numbers must be this run's.
check s4.report -- bash "$C/s4-report.sh"

# T3 in the browser, and screen-reader mode under a flood.
measure browser --timeout 900 -- bash "$C/browser-perf.sh"
metric browser predicted_echo_p95 .predicted_echo_ms.p95 le 20 ms "T3: predicted echo within 1 vsync (16.7 ms)"
metric browser predicted_echo_frames .predicted_echo_frames_max le 1 frames "T3: in the first frame after the key"
metric browser predicted_echo_samples .predicted_echo_ms.n ge 200 keys "predictions shown at 100 ms injected latency"
metric browser typeahead_mispredicted .mispredicted le 0 count "plain typing at a shell prompt"
metric browser echo_onscreen_p95 .echo_onscreen_ms.p95 le 33 ms "T3: on screen by RTT + 1 vsync (lab rig)"
metric browser sr_longest_task .sr_longest_task_ms le 100 ms "screen-reader mode during a 5 s flood"

