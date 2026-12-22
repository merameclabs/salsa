#!/usr/bin/env bash
# Gate 22: Kill switch, budgets and rate limits. Run with `just gate`.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, this gate's
#   included.
# - This gate adds:
#   - the required-test lists;
#   - `salsa agent` and the kill log, with and without a server, across restarts, and in --dev;
#   - a kill from the page: sessions, every kind of job, calls in flight, approvals, the audit, the
#     lift;
#   - the agents API's rules;
#   - [limits]: calls, sessions and jobs, on MCP and REST;
#   - how fast a kill is done, through the page and through the CLI (T10).
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test and e2e
# checks; these lines stop them from being deleted, renamed or ignored. The last ten are earlier
# gates' tests that this gate's work changed. The six on the second and third lines cover scripts
# under dash, kills not yet done, file requests and abandoned opens, the timeout watchdog, and a
# run counted twice.
check tests.required -- bash "$C0/require-rust-tests.sh" store_holds_kills kill_script_stops_process_groups \
  scripts_run_under_dash undone_kills_wait_for_ready a_kill_cuts_file_requests an_abandoned_open_keeps_its_place \
  job_script_times_out a_run_counts_once \
  adapter_kill_reaches_launched_jobs kills_close_sessions_end_calls_and_refuse agents_api_follows_the_rules \
  limits_config_is_checked calls_are_rate_limited_per_agent budgets_count_sessions_and_jobs \
  store_creates_and_migrates_schema principals_store_and_roles audit_entries_chain_and_verify \
  store_holds_policies_and_tags oauth_store_holds_clients_grants_and_refresh_tokens \
  store_holds_connector_tokens_and_job_owners every_route_denies_unauthenticated_access \
  request_checks_follow_sec_fetch_site ipc_channels_check_versions mcp_tool_definitions_follow_the_rules
check e2e.required -- bash "$C/e2e-required.sh"

# Black-box behaviour, from the scripts beside this file.
check kill.cli --timeout 600 -- bash "$C/killcli.sh"
check kill.edge --timeout 600 -- bash "$C/kill.sh"
check kill.page --timeout 300 -- bash "$C/agents.sh"
check limits.edge --timeout 600 -- bash "$C/limits.sh"

# Performance on the reference machine: a kill is done well within T10's 2 s, a job that ignores
# TERM aside (kill.edge checks that one). Through the CLI, the 100 ms poll and a process start come
# on top.
measure killperf --timeout 900 -- bash "$C/perf.sh"
metric killperf kill_p50 .kill_ms.p50 le 500 ms "T10: kill ≤ 2 s at p99 on a connected gateway (expected about 150)"
metric killperf kill_p99 .kill_ms.p99 le 2000 ms "T10: kill ≤ 2 s at p99 on a connected gateway"
metric killperf kill_cli_p50 .kill_cli_ms.p50 le 700 ms "T10, through salsa agent kill (expected about 250)"
metric killperf kill_cli_p95 .kill_cli_ms.p95 le 2000 ms "T10, through salsa agent kill"
