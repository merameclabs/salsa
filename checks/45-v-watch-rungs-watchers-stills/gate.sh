#!/usr/bin/env bash
# Gate 45: V watch rungs, watchers, stills and the frame budget. Run with
# `just gate`. Line types: tools/checks/gatelib.sh.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, the new ones
#   included.
# - This gate adds the required-test lists, the golden vectors' named cases, and black-box checks
#   with `salsa-dev probe desktop` as the opener and `salsa-dev probe watch` as each watcher
#   against salsa serve --dev, on vnc testenvs playing ffplay's testsrc2 and on FreeRDP's shadow
#   server; then a measure of joins, the native rung beside watchers, and stills.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored or skipped. They run in gate 00's
# rust.test, web.unit and e2e checks; these lines stop them from being deleted, renamed or ignored.
# The last six Rust tests are earlier gates'.
check tests.required -- bash "$C0/require-rust-tests.sh" \
  rungs_number_their_access_units_from_one_counter the_watch_rung_fits_1080p_and_paces_its_frames \
  the_watch_rung_has_two_temporal_layers a_rung_level_change_rebuilds_its_encoder_with_a_key_frame \
  a_stopped_rung_sends_nothing_until_started stills_are_jpegs_of_the_picture_fitted_into_1280x720 \
  stills_and_watchers_round_trip the_opener_gets_the_native_rung_and_others_the_watch_rung \
  a_join_never_asks_the_native_rung_for_a_key_frame join_key_frames_are_one_per_rung_every_2_s \
  joiners_see_a_still_before_their_key_frame a_congested_watcher_drops_only_droppable_frames \
  a_watcher_behind_rejoins_with_a_still_and_a_key_frame a_congested_watcher_never_holds_the_watch_rung \
  a_rung_is_held_while_unwanted_and_stops_after_10_s stills_slots_get_a_changed_picture_at_most_twice_a_second \
  an_open_asking_for_stills_is_refused an_access_unit_is_droppable_when_no_nal_unit_is_a_reference \
  watchers_lists_attached_slots_with_names_roles_and_numbers a_lone_session_gets_no_watchers_message \
  the_budget_plan_degrades_the_best_level_highest_cost_newest_first native_rungs_are_never_degraded \
  watch_levels_fall_at_once_and_rise_one_step_every_2_s a_watch_rung_off_sends_its_watchers_stills \
  desktop_opens_beyond_the_budget_are_refused_at_capacity an_agent_desktop_open_beyond_the_budget_is_rate_limited \
  config_budget_bounds_and_defaults \
  v_viewers_start_at_a_key_frame the_encoder_is_held_without_a_v_viewer encode_makes_key_frames_and_refines \
  watchers_join_an_agent_desktop_by_its_handle visible_again_restarts_v_from_a_key_frame \
  ipc_channels_check_versions
check web.unit-required -- bash "$C/web-unit-required.sh"
check e2e.required -- bash "$C/e2e-required.sh"
check vectors.cases -- bash "$C/vector-cases.sh"
check swp.vectors -- bash "$C0/vectors-cover.sh" --min-total 365 --min-invalid 194 17:Still 0:Watchers

# Black-box behaviour.
check rungs.native -- bash "$C/rungs.sh"
check rungs.drops -- bash "$C/drops.sh"
check stills.egress -- bash "$C/stills.sh"
check watchers.list -- bash "$C/watchers.sh"
check budget.admit -- bash "$C/budget.sh"
check rungs.rdp -- bash "$C/rdp.sh"

# Performance on the reference machine: release builds, salsa serve --dev, a 1920x1080 vnc testenv
# playing testsrc2; the native rung's windows keep every CPU awake.
measure watch --timeout 900 -- bash "$C/perf.sh"
metric watch join_still_p50 .join_still_ms.p50 le 150 ms "none: the design's immediate still while a joiner waits (display-and-media §7.2). A 1280x720 JPEG of a 1920x1080 picture; expected about 40"
metric watch join_still_p95 .join_still_ms.p95 le 400 ms "the same"
metric watch join_key_p95 .join_key_ms.p95 le 2600 ms "at most one join IDR per rung every 2 s (display-and-media §7.2): 2,000 plus an encode"
metric watch join_key_max .join_key_ms.max le 3000 ms "the same"
metric watch join_samples .join_key_ms.n ge 30 joins "joins measured"
metric watch native_fps_ratio .native_fps_ratio ge 0.8 ratio "D2: a watcher's link never degrades the source. The opener's access units a second with two watchers reading and one stalled, over alone. Expected about 0.95"
metric watch native_gateway_watched_p50 .native_gateway_ms.p50 le 20 ms "T2v: the gateway's share of software V's 20 ms; gate 25's v_gateway_p50 is <= 10 with one stream, and the watch rung encodes after the native on the same thread. Expected about 8"
metric watch native_gateway_watched_p95 .native_gateway_ms.p95 le 40 ms "the same"
metric watch still_encode_p95 .still_ms.p95 le 100 ms "none: salsa frame's still of a 1920x1080 picture into 1280x720. Expected about 30"
metric watch still_kb_p50 .still_kb.p50 le 250 KB "none: a 1280x720 JPEG at quality 75 of testsrc2 and an xterm. Expected about 80"
