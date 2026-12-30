#!/usr/bin/env bash
# Gate 44: Desktop safety: screen-bound approvals, safety checks and evidence. Run with
# `just gate`. Line types: tools/checks/gatelib.sh.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, the new ones
#   included.
# - This gate adds the required-test lists, and black-box checks with an agent client
#   (agent44.py, on gate 43's agent43.py and gate 30's desk.py) against salsa serve --dev,
#   on gate 43's scene desktop (an RFB server whose picture changes on a control FIFO) as an
#   untagged target and one tagged prod, and on FreeRDP's shadow server; the recording read back
#   through `salsa recording export`; and a measure of a held act, a confirmed act and the
#   trajectory export.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored or skipped. They run in gate 00's
# rust.test and web.unit checks; these lines stop them from being deleted, renamed or ignored. The
# last four Rust tests are earlier gates'.
check tests.required -- bash "$C0/require-rust-tests.sh" \
  approvals_bind_the_tiles_under_their_targets an_act_without_a_still_target_binds_the_whole_screen \
  a_confirmed_act_runs_only_on_the_screen_it_was_confirmed_on a_confirmed_act_is_stale_once_its_step_changed \
  a_confirmed_act_runs_only_at_the_places_it_was_held_at an_agent_at_its_pending_cap_gets_no_approval_screen \
  a_stale_approval_runs_nothing_and_the_same_call_asks_again the_approval_screen_takes_no_events_and_sets_no_base \
  approval_screens_are_served_to_the_approver_alone approval_items_carry_their_screen_and_safety_checks \
  model_safety_holds_an_act_the_policy_allows a_confirmed_act_acknowledges_its_safety_checks \
  acts_record_the_observation_they_were_based_on approvals_are_recorded_with_their_screen_once \
  recorders_take_evidence_approvals_and_images image_records_hold_a_hash_an_offset_and_a_piece \
  trajectory_export_lists_calls_approvals_and_images trajectory_export_reads_sse_and_rest_replies \
  trajectory_export_counts_partial_images \
  approvals_bind_wait_and_expire an_item_shows_what_runs mcp_tool_definitions_follow_the_rules \
  mcp_tool_arguments_match_rest
check web.unit-required -- bash "$C/web-unit-required.sh"

# Black-box behaviour.
check approve.screen -- bash "$C/screen.sh"
check approve.stale -- bash "$C/stale.sh"
check approve.safety -- bash "$C/safety.sh"
check evidence.record -- bash "$C/evidence.sh"
check approve.rdp -- bash "$C/rdp.sh"

# Performance on the reference machine: release builds, salsa serve --dev, the scene desktop
# tagged prod at 1024 x 768, every CPU kept awake. A hold is timed 3.1 s after the last act, past the
# wait a hold makes for what an act draws late (from 22 December 2026 until this changed, the wait
# was what held_act measured); perf.sh fails when a hold straight after an act doesn't wait.
measure approve --timeout 900 -- bash "$C/perf.sh"
metric approve held_act_p50 .held_ms.p50 le 80 ms "none for a hold; gate 08's warm MCP call (<= 80). The decision, the approval's 1024x768 screen and the approval. Expected about 15"
metric approve held_act_p95 .held_ms.p95 le 150 ms "the same (gate 08's <= 150)"
metric approve confirmed_act_p50 .confirmed_ms.p50 le 80 ms "none; gate 08's warm MCP call (<= 80). Gate 43's stale check and this gate's step and screen checks on a still screen, then the click. Expected about 10"
metric approve confirmed_act_p95 .confirmed_ms.p95 le 150 ms "the same (gate 08's <= 150)"
metric approve trajectory_export_ms .export_ms le 1000 ms "none; salsa recording export --format trajectory --images of about 100 calls and 30 approval screens, the median of 3. Expected about 300"
metric approve approve_samples .held_ms.n ge 30 acts "held and confirmed pairs measured"
