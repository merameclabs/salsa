#!/usr/bin/env bash
# Gate 13: Service principals and DPoP. Run with `just gate`.
# - Gate 00 builds the release binaries and runs every Rust test, this gate's included.
# - The agent checks of gates 05 to 09 get each request's DPoP headers from `salsa-dev agent
#   headers`, with --dev's agent file.
# - This gate adds required-test lists, RFC 9449's vectors, and black-box checks of principals,
#   the token endpoint, DPoP-bound requests, the agent API in login mode, --dev's files, and what
#   stays out of logs and state.
# - It adds a performance limit on the agent auth path.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test; these
# lines stop them from being deleted, renamed or ignored. The second half are earlier gates' tests
# that service principals changed.
check tests.required -- bash "$C0/require-rust-tests.sh" principals_store_and_roles dpop_rfc9449_examples_verify \
  dpop_proofs_are_checked client_assertions_are_checked access_tokens_are_checked \
  token_endpoint_follows_the_rules agent_requests_need_a_dpop_bound_token \
  agent_sessions_are_bound_to_their_principal agent_files_are_read_and_checked \
  api_rejects_missing_or_wrong_token api_rejects_cross_origin dev_api_file_is_private api_open_key_is_idempotent \
  every_route_denies_unauthenticated_access request_checks_follow_sec_fetch_site store_creates_and_migrates_schema \
  mcp_proxy_builds_headers mcp_proxy_relays_answers
check agent.vectors -- bash "$C/vectors.sh"

# Black-box behaviour, from the scripts beside this file.
check agent.principals -- bash "$C/principals.sh"
check agent.token -- bash "$C/token.sh"
check agent.requests -- bash "$C/requests.sh"
check agent.login -- bash "$C/login.sh"
check agent.dev -- bash "$C/dev.sh"
check agent.hygiene -- bash "$C/hygiene.sh"

# Performance on the reference machine: the token and proof every agent run pays.
measure agent --timeout 300 -- bash "$C/perf.sh"
metric agent agent_auth_p50 .auth_ms.p50 le 10 ms "a warm trivial salsa exec in ≤ 150 ms; every agent run pays a token and its proofs (about 1–2 ms)"
metric agent agent_auth_p95 .auth_ms.p95 le 20 ms "a warm trivial salsa exec in ≤ 150 ms; every agent run pays a token and its proofs"
