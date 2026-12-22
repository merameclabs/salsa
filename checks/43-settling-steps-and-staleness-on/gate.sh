#!/usr/bin/env bash
# Gate 43: Settling, steps and staleness on desktops. Run with `just gate`. Line
# types: tools/checks/gatelib.sh.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, the new ones
#   included (and gate 42's e2e test draws the new hosts' fixture in the page).
# - This gate adds the required-test list; a real host's drag recording as a hosts' fixture
#   through FreeRDP's oracle (drag-fixture.py); black-box checks with an agent client (agent43.py,
#   on gate 30's desk.py) against salsa serve --dev, on a scripted RFB server whose picture changes
#   in timed scenes and on a control FIFO (scenes.py), and on FreeRDP's shadow server; and a
#   measure of the settle's overhead and of the first act's check.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored or skipped. They run in gate 00's
# rust.test check; these lines stop them from being deleted, renamed or ignored. Four cover blank
# screens and Windows logons. Six after them are earlier gates' tests. The last three cover the
# drag fixture's rows 292 and 293, a revoke or freeze during the drain, and tiles after a Layout.
check tests.required -- bash "$C0/require-rust-tests.sh" \
  tiles_hash_each_64_pixel_square_of_the_picture tiles_report_only_what_changed \
  progressive_tiles_refine_until_their_final_pass windows_progressive_passes_are_seen_refining \
  settle_change_then_quiet_waits_for_a_change_then_quiet settle_quiet_honours_min_ms_and_quiet_ms \
  settle_change_returns_at_the_first_change settle_times_out_unsettled \
  settle_excludes_active_and_ignored_tiles settle_waits_while_progressive_tiles_refine \
  activity_and_events_count_only_changes_outside_acts events_are_reported_once \
  the_first_act_after_an_observation_is_checked a_stale_act_runs_nothing_and_returns_a_fresh_observation \
  acts_after_a_display_change_are_stale the_drain_waits_at_most_300_ms \
  mcp_stale_observation_carries_the_screen_and_one_line \
  settle_never_answers_settled_on_a_blank_screen settle_waits_for_a_pending_windows_logon \
  a_picture_of_one_colour_is_blank a_windows_server_is_known_by_its_demand_active \
  desktop_return_waits_for_a_quiet_display mcp_desktop_results_carry_the_image_and_one_line \
  mcp_tool_definitions_follow_the_rules mcp_tool_arguments_match_rest ipc_channels_check_versions \
  host_fixtures_replay_to_their_recorded_pictures drag_fixture_row_292_is_redrawn_and_row_293_is_the_hosts \
  a_revoke_or_a_freeze_during_the_drain_runs_nothing an_observation_carries_only_its_pictures_tiles

# Black-box behaviour.
check drag.fixture -- python3 -I "$C/drag-fixture.py"
check settle.corpus -- bash "$C/corpus.sh"
check settle.modes -- bash "$C/modes.sh"
check stale.acts -- bash "$C/stale.sh"
check desk.rdp -- bash "$C/rdp.sh"

# Performance on the reference machine: release builds, salsa serve --dev, the scene desktop at
# 1024 x 768, every CPU kept awake.
measure settle --timeout 900 -- bash "$C/perf.sh"
metric settle settle_overhead_p50 .overhead_ms.p50 le 100 ms "T9: observe-after-act <= settle + 100 ms at p50 (the plan's target is the limit). Expected about 45: the Done's path, then a 1024x768 PNG"
metric settle settle_overhead_p95 .overhead_ms.p95 le 250 ms "T9, as above"
metric settle first_act_p50 .first_act_ms.p50 le 80 ms "none for an act; gate 08's warm MCP call (<= 80). The drain and the tile check on a still screen. Expected about 25"
metric settle first_act_p95 .first_act_ms.p95 le 150 ms "the same (gate 08's <= 150)"
metric settle settle_samples .overhead_ms.n ge 30 acts "settles measured"
