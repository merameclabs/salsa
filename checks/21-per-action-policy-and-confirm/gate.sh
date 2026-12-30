#!/usr/bin/env bash
# Gate 21: Per-action policy and confirm. Run with `just gate`.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, this gate's
#   included.
# - This gate adds:
#   - the required-test lists;
#   - Cedar's place in the dependency tree;
#   - policies and tags through the CLIs and the config;
#   - decisions at the edge: the built-in's matrix, REST, the audit's hash, a policy set live,
#     failing closed, service principals, the principal's attributes, the caps;
#   - confirming through MRTR: URL and form elicitation, requestState's checks, waits, declines;
#   - approval_required, wait_event and the approvals API, for a client of an older MCP too;
#   - how fast decided calls run, and how fast a confirmed one resumes.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test and e2e
# checks; these lines stop them from being deleted, renamed or ignored. The last eight are earlier
# gates' tests that this gate's work changed.
check tests.required -- bash "$C0/require-rust-tests.sh" policy_files_are_checked \
  policy_matrix_decides_by_class_tag_and_principal store_holds_policies_and_tags \
  calls_map_to_actions_and_are_decided approvals_bind_wait_and_expire request_state_is_sealed_and_bound \
  mcp_confirms_through_elicitation a_link_declined_at_once_is_no_ones_answer approvals_api_follows_the_rules \
  store_creates_and_migrates_schema principals_store_and_roles oauth_store_holds_clients_grants_and_refresh_tokens \
  audit_entries_chain_and_verify store_holds_connector_tokens_and_job_owners every_route_denies_unauthenticated_access \
  request_checks_follow_sec_fetch_site mcp_tool_definitions_follow_the_rules
check e2e.required -- bash "$C/e2e-required.sh"
check policy.deps -- bash "$C/deps.sh"

# Black-box behaviour, from the scripts beside this file.
check policy.cli --timeout 300 -- bash "$C/policy.sh"
check policy.edge --timeout 600 -- bash "$C/decide.sh"
check confirm.mrtr --timeout 600 -- bash "$C/confirm.sh"
check confirm.page --timeout 600 -- bash "$C/approvals.sh"
check confirm.older --timeout 300 -- bash "$C/older.sh"

# The bench's steps, a few of each and untimed, before a merge: the measure below runs on main
# alone, so this is what tells a change that breaks what the bench reads.
check bench.paths --timeout 300 -- env POLICYPERF_WARM=1 POLICYPERF_RUNS=3 POLICYPERF_CONFIRMS=2 bash "$C/perf.sh"

# Performance on the reference machine: a decision costs a warm command almost nothing, and a
# confirmed call resumes as fast as a warm one.
measure policyperf --timeout 600 -- bash "$C/perf.sh"
metric policyperf policy_run_warm_p50 .policy_run_ms.p50 le 80 ms "a warm trivial agent command ≤ 150 ms; gate 08's mcp_run_warm_p50 limit (expected about 16)"
metric policyperf policy_run_warm_p95 .policy_run_ms.p95 le 150 ms "the same (gate 08's mcp_run_warm_p95 limit)"
metric policyperf confirm_resume_p50 .confirm_resume_ms.p50 le 80 ms "once confirmed, a held command runs as a warm one (expected about 17)"
metric policyperf confirm_resume_p95 .confirm_resume_ms.p95 le 150 ms "the same"
