#!/usr/bin/env bash
# Gate 30: Agent desktops: observe and act. Run with `just gate`. Line types:
# tools/checks/gatelib.sh.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, the new ones
#   included.
# - This gate adds the required-test list and black-box checks with an agent client
#   (checks/desk.py, on gate 21's mcp21.py) against salsa serve --dev: a scripted RFB server
#   (checks/fake_desktop.py) that draws a known picture and logs every input event, x11vnc and
#   FreeRDP's shadow server. Its measure times an agent's first observation, an observe and a click.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored or skipped. They run in gate 00's rust.test
# and web.unit checks; these lines stop them from being deleted, renamed or ignored. The last six
# are earlier gates' tests.
check tests.required -- bash "$C0/require-rust-tests.sh" fit_and_maps_round_as_specified \
  observe_scales_by_area_and_crops_regions observe_skips_an_unchanged_picture_and_caps_bytes \
  observe_draws_the_pointer_only_when_asked vnc_agent_mode_asks_for_lossless_encodings_only \
  rdp_agent_profile_turns_off_wallpaper_animations_and_blink desktop_agent_sessions_record_calls \
  agent_desktop_sessions_open_close_and_end agent_desktop_sessions_are_killed_and_counted \
  desktop_actions_validate_before_any_runs desktop_coordinates_map_from_each_space \
  desktop_keys_and_text_become_keysyms desktop_act_releases_what_it_holds \
  desktop_return_waits_for_a_quiet_display desktop_acts_run_one_at_a_time_across_lanes \
  desktop_act_replays_without_a_stale_image desktop_calls_are_decided_as_observe_pointer_or_keyboard \
  mcp_desktop_results_carry_the_image_and_one_line policy_knows_the_desktop_classes \
  exec_closes_a_desktop_session_it_opened \
  mcp_tool_definitions_follow_the_rules mcp_tool_arguments_match_rest openapi_lists_every_route \
  mcp_takes_connector_tokens_within_their_scope ipc_channels_check_versions \
  policy_matrix_decides_by_class_tag_and_principal
check web.unit-required -- bash "$C/web-unit-required.sh"

# Black-box behaviour.
check desk.deps -- bash "$C/deps.sh"
check desk.open -- bash "$C/open.sh"
check desk.observe -- bash "$C/observe.sh"
check desk.act -- bash "$C/act.sh"
check desk.typing -- bash "$C/typing.sh"
check desk.guards -- bash "$C/guards.sh"

# Performance on the reference machine: release builds, salsa serve --dev, an x11vnc and a
# shadow-server testenv at 1024 x 768, and the fake desktop at 1920 x 1080.
measure desk --timeout 900 -- bash "$C/perf.sh"
metric desk desk_open_vnc_p50 .open_vnc_ms.p50 le 1500 ms "T4: an agent's first settled observation < 3 s. Expected about 600: three processes, RFB, the 150 ms quiet wait, the PNG"
metric desk desk_open_vnc_p95 .open_vnc_ms.p95 le 3000 ms "T4, as above"
metric desk desk_open_rdp_p50 .open_rdp_ms.p50 le 1500 ms "T4, as above. Expected about 750: gate 26's first frame (about 400) and the same"
metric desk desk_observe_p50 .observe_ms.p50 le 100 ms "T9: observe-after-act <= settle + 100 ms (p50). Expected about 50: 1920x1080 scaled to 1365x768, PNG, base64"
metric desk desk_observe_p95 .observe_ms.p95 le 250 ms "T9, as above"
metric desk desk_act_p50 .act_ms.p50 le 80 ms "none for an act; gate 08's warm MCP call (<= 80). Expected about 16"
metric desk desk_act_p95 .act_ms.p95 le 150 ms "the same (gate 08's <= 150)"
metric desk desk_samples .observe_ms.n ge 50 calls "observations measured"
