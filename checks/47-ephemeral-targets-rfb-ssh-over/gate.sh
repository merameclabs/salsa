#!/usr/bin/env bash
# Gate 47: ephemeral targets, RFB/SSH over WebSocket, destination policy. Run with
# `just gate`. Line types: tools/checks/gatelib.sh.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, the new ones
#   included.
# - This gate adds the required-test list, the dependency and dev-shell check, and black-box
#   checks of WebSocket targets (behind `salsa-dev testenv wsproxy`, in front of websockify and
#   websocat), of the destination allow-list (in a network namespace), of sandbox targets over REST
#   (in --dev, and in login mode with two service principals), of session_open's ephemeral, and of
#   idle suspend and resume; then a measure of opens and resumes over WebSocket.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test; this
# line stops them from being deleted, renamed or ignored. The last three are earlier gates'.
check tests.required -- bash "$C0/require-rust-tests.sh" \
  websocket_targets_validate_url_headers_and_pin target_rows_carry_websocket_and_sandbox_columns \
  sandboxes_config_validates_its_lists sandbox_destinations_follow_the_allow_list \
  the_dialer_confines_sandbox_targets_alone \
  websocket_upgrade_sends_the_targets_headers websocket_stream_carries_bytes_both_ways \
  websocket_answers_map_to_fail_codes websocket_trust_is_the_pin_or_the_web_pki \
  ssh_and_vnc_sessions_run_over_a_websocket header_values_come_from_the_vault_or_the_registration \
  agents_register_replace_and_remove_sandbox_targets registration_validates_every_field \
  a_sandbox_target_is_its_owners_alone registration_refuses_connector_tokens_and_limited_clients \
  a_principal_holds_at_most_16_sandbox_targets sandbox_targets_expire_and_end_their_sessions \
  sandbox_targets_go_when_the_server_starts held_values_reach_no_log_audit_or_store \
  session_open_takes_target_or_ephemeral an_ephemeral_session_registers_its_target_and_removes_it_at_the_end \
  an_ephemeral_retry_returns_the_same_session an_ephemeral_ssh_login_failure_names_the_principal_and_ca \
  idle_sessions_suspend_and_keep_their_handle the_next_call_resumes_and_says_so_once \
  an_act_from_before_a_resume_is_stale watchers_keep_a_session_from_suspending \
  a_persons_join_resumes_a_suspended_session a_failed_resume_leaves_the_session_suspended \
  a_session_suspended_for_a_day_ends \
  the_idle_ttl_waits_for_the_lease agent_desktop_sessions_open_close_and_end mcp_tool_definitions_follow_the_rules

# The adapter's new crates and nothing it mustn't link; websockify and websocat in the dev shell.
check deps -- bash "$C/deps.sh"

# Black-box behaviour.
check ws.targets --timeout 600 -- bash "$C/ws.sh"
check sandbox.policy --timeout 600 -- bash "$C/policy.sh"
check sandbox.register --timeout 600 -- bash "$C/register.sh"
check sandbox.owners --timeout 600 -- bash "$C/owners.sh"
check sandbox.ephemeral --timeout 600 -- bash "$C/ephemeral.sh"
check idle.suspend --timeout 600 -- bash "$C/suspend.sh"

# Performance on the reference machine: release builds, salsa serve --dev, targets behind wsproxy
# in front of websocat (ssh) and websockify (a 1024x768 vnc testenv), every CPU kept awake.
measure ws --timeout 900 -- bash "$C/perf.sh"
metric ws ws_ssh_open_p50 .ssh_open_ms.p50 le 400 ms "T4: SSH < 0.5 s (LAN, p50). An agent's session_open over TLS, the upgrade and websocat; gate 05's cold exec over TCP <= 400. Expected about 150"
metric ws ws_ssh_open_p95 .ssh_open_ms.p95 le 800 ms "the same"
metric ws ws_exec_warm_p50 .exec_warm_ms.p50 le 80 ms "none: gate 05's warm exec (<= 80), now over WebSocket. Expected about 25"
metric ws ws_exec_warm_p95 .exec_warm_ms.p95 le 150 ms "the same (gate 05's <= 150)"
metric ws ws_vnc_open_p50 .vnc_open_ms.p50 le 1500 ms "T4: an agent's first settled observation on a warm target < 3 s; gate 30's limit over TCP. Expected about 700"
metric ws ws_vnc_open_p95 .vnc_open_ms.p95 le 3000 ms "T4, as above"
metric ws resume_vnc_p50 .resume_vnc_ms.p50 le 1500 ms "T4: an agent's first settled observation < 3 s. An observe on a suspended desktop, reconnect included. Expected about 700"
metric ws resume_vnc_p95 .resume_vnc_ms.p95 le 3000 ms "T4, as above"
metric ws resume_ssh_p50 .resume_ssh_ms.p50 le 400 ms "T4: SSH < 0.5 s. A shell_run on a suspended ssh session, reconnect included. Expected about 180"
metric ws resume_ssh_p95 .resume_ssh_ms.p95 le 800 ms "the same"
metric ws ws_samples .samples ge 10 samples "the fewest samples of any of the five"
