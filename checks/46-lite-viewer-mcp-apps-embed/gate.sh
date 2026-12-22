#!/usr/bin/env bash
# Gate 46: lite viewer, MCP Apps embed and request_human. Run with `just gate`.
# Line types: tools/checks/gatelib.sh.
# - Gate 00 builds the web client (web/dist/mcp-app/live-view.html included) and the
#   release binaries, and runs every Rust, web and e2e test, the new ones included.
# - This gate adds the required-test lists, the golden vectors' named cases, the live view file's
#   shape, black-box checks of MCP Apps at /mcp (apps.py, as --dev's agent), of /swp/live and
#   live-view slots (`salsa-dev probe watch --live`), of request_human, and of live views held while
#   a person holds the lease; then a measure of the live view in Chromium, inside the stand-in MCP
#   Apps host (web/tests/apps-host/).
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored or skipped. They run in gate 00's
# rust.test, web.unit and e2e checks; these lines stop them from being deleted, renamed or ignored.
# The last three Rust tests are earlier gates'.
check tests.required -- bash "$C0/require-rust-tests.sh" \
  lease_request_fields_round_trip view_tickets_are_key_bound_single_use_and_join_only \
  swp_live_takes_any_origin_and_only_view_tickets a_live_view_joins_only_its_principals_desktop \
  a_live_view_slot_is_view_only live_views_are_held_while_a_person_holds_the_lease \
  a_held_live_view_returns_with_a_still_and_a_key_frame mcp_apps_are_offered_only_to_ui_clients \
  the_live_view_resource_declares_its_wss_origin live_view_ticket_answers_desktops_and_ssh_sessions \
  the_embeds_lease_only_stops_the_agent app_tool_definitions_follow_the_rules \
  request_human_pauses_the_session_and_answers_at_once request_human_answers_an_open_request_again \
  a_request_is_taken_done_or_declined_by_the_person a_request_expires_and_returns_the_lease_it_paused \
  request_human_validates_kind_reason_and_timeout request_human_while_a_person_holds_the_lease_is_control_revoked \
  wait_event_reports_the_newest_request human_requests_are_audited_and_shown_to_watchers \
  mcp_tool_definitions_follow_the_rules routes_and_security_headers request_checks_follow_sec_fetch_site
check web.unit-required -- bash "$C/web-unit-required.sh"
check e2e.required -- bash "$C/e2e-required.sh"
check vectors.cases -- bash "$C/vector-cases.sh"
check swp.vectors -- bash "$C0/vectors-cover.sh" --min-total 370 --min-invalid 198 0:Lease

# Black-box behaviour.
check live.html -- bash "$C/html.sh"
check apps.mcp -- bash "$C/apps.sh"
check live.endpoint --timeout 600 -- bash "$C/live.sh"
check human.request --timeout 600 -- bash "$C/request.sh"
check live.hold --timeout 600 -- bash "$C/hold.sh"

# Performance on the reference machine: release builds, the e2e suite's salsa serve --dev, a
# 1024x768 vnc testenv playing testsrc2, the live view in the stand-in host, every CPU kept awake.
measure live --timeout 900 -- bash "$C/perf.sh"
metric live live_first_picture_p50 .first_picture_ms.p50 le 1000 ms "T4: first frame < 1.5 s (RDP, LAN, p50). A ticket call through the host, the handshake, Join and the join still; expected about 300"
metric live live_first_picture_p95 .first_picture_ms.p95 le 2000 ms "the same"
metric live live_samples .first_picture_ms.n ge 10 views "views measured"
metric live live_fps .fps ge 20 fps "none: the watch rung's 30 frames a second, decoded on the main thread of the host's iframe. Expected about 28"
