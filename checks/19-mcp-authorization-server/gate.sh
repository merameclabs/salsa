#!/usr/bin/env bash
# Gate 19: Control as the MCP authorization server. Run with `just gate`.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, this gate's
#   included.
# - This gate adds:
#   - the required-test lists;
#   - discovery and /mcp's challenges, `salsa client`, the authorization code flow and the token
#     endpoint through a scripted client, hosted clients on /mcp, CIMD clients and the SSRF table in
#     a private network namespace, the MCP conformance suite's authorization-server scenarios, and
#     secrets kept out of logs and the store;
#   - how fast client tokens drive MCP and refresh.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test and e2e
# checks; these lines stop them from being deleted, renamed or ignored. The last nine are earlier
# gates' tests that this gate's work changed.
check tests.required -- bash "$C0/require-rust-tests.sh" oauth_store_holds_clients_grants_and_refresh_tokens \
  client_metadata_documents_are_checked redirect_uris_match_exactly_or_by_loopback_port \
  authorization_codes_are_single_use_and_bound refresh_tokens_rotate_and_a_replay_revokes_the_grant \
  client_tokens_are_checked egress_refuses_special_use_addresses client_metadata_fetch_is_bounded \
  authorization_endpoint_follows_the_rules token_endpoint_issues_client_tokens \
  mcp_takes_client_tokens_for_their_user_and_client \
  every_route_denies_unauthenticated_access request_checks_follow_sec_fetch_site store_creates_and_migrates_schema \
  ipc_channels_check_versions token_endpoint_follows_the_rules agent_requests_need_a_dpop_bound_token \
  users_key_ids_and_renewal principals_store_and_roles audit_entries_chain_and_verify
check e2e.required -- bash "$C/e2e-required.sh"

# Black-box behaviour, from the scripts beside this file.
check oauth.discovery --timeout 300 -- bash "$C/discovery.sh"
check oauth.clients --timeout 120 -- bash "$C/clients.sh"
check oauth.flow --timeout 600 -- bash "$C/flow.sh"
check oauth.mcp --timeout 600 -- bash "$C/mcp.sh"
check oauth.cimd --timeout 600 -- bash "$C/cimd.sh"
check oauth.conformance --timeout 600 -- bash "$C/conformance.sh"
check oauth.hygiene --timeout 300 -- bash "$C/hygiene.sh"

# Performance on the reference machine: client tokens drive MCP as fast as service principals do,
# and a refresh is cheap.
measure oauthperf --timeout 600 -- bash "$C/perf.sh"
metric oauthperf bearer_run_warm_p50 .bearer_run_ms.p50 le 80 ms "a warm trivial agent command ≤ 150 ms; gate 08's mcp_run_warm_p50 limit (expected about 20)"
metric oauthperf bearer_run_warm_p95 .bearer_run_ms.p95 le 150 ms "the same (gate 08's mcp_run_warm_p95 limit)"
metric oauthperf refresh_p95 .refresh_ms.p95 le 50 ms "none: a client refreshes every 10 minutes (expected a few ms)"
