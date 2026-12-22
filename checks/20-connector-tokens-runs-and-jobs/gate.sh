#!/usr/bin/env bash
# Gate 20: Connector tokens, runs and bound jobs. Run with `just gate`.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, this gate's
#   included.
# - This gate adds:
#   - the required-test lists;
#   - connector tokens: minting, the matrix at /mcp, the principal, refusals, a restart,
#     revocation, the cap of 50 and hygiene;
#   - consent narrowing an app's targets, and the intersection with the user's;
#   - handles bound to their run;
#   - jobs bound to their owner, run and target, across a restart;
#   - how fast connector tokens drive MCP and poll jobs.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test and e2e
# checks; these lines stop them from being deleted, renamed or ignored. The last nine are earlier
# gates' tests that this gate's work changed.
check tests.required -- bash "$C0/require-rust-tests.sh" store_holds_connector_tokens_and_job_owners \
  connector_tokens_are_checked effective_rights_intersect_user_grant_and_token \
  connector_token_api_follows_the_rules mcp_takes_connector_tokens_within_their_scope consent_may_narrow_targets \
  handles_are_bound_to_their_run jobs_are_bound_to_their_owner \
  store_creates_and_migrates_schema principals_store_and_roles oauth_store_holds_clients_grants_and_refresh_tokens \
  audit_entries_chain_and_verify every_route_denies_unauthenticated_access request_checks_follow_sec_fetch_site \
  users_key_ids_and_renewal authorization_endpoint_follows_the_rules mcp_takes_client_tokens_for_their_user_and_client
check e2e.required -- bash "$C/e2e-required.sh"

# Black-box behaviour, from the scripts beside this file.
check conn.tokens --timeout 600 -- bash "$C/tokens.sh"
check conn.consent --timeout 300 -- bash "$C/consent.sh"
check runs.handles --timeout 600 -- bash "$C/runs.sh"
check jobs.owner --timeout 600 -- bash "$C/jobs.sh"

# Performance on the reference machine: connector tokens drive MCP as fast as client tokens do, and
# a job's owner costs a poll almost nothing.
measure connperf --timeout 600 -- bash "$C/perf.sh"
metric connperf connector_run_warm_p50 .connector_run_ms.p50 le 80 ms "a warm trivial agent command ≤ 150 ms; gate 08's mcp_run_warm_p50 limit (expected about 17)"
metric connperf connector_run_warm_p95 .connector_run_ms.p95 le 150 ms "the same (gate 08's mcp_run_warm_p95 limit)"
metric connperf job_poll_warm_p50 .job_poll_ms.p50 le 80 ms "a warm trivial agent command ≤ 150 ms; a poll is part of one"
metric connperf job_poll_warm_p95 .job_poll_ms.p95 le 150 ms "the same"
