#!/usr/bin/env bash
# Gate 10: Identity: OIDC login, roles and target inventory. Run with `just gate`.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, this gate's sign-in
#   tests included.
# - The earlier gates run in dev mode, unchanged, with their [[target]] tables provisioning the
#   inventory.
# - This gate adds required-test lists and the dependency rule for control.
# - It adds black-box checks of login mode, through a test IdP (Dex) and curl: the inventory's
#   CLIs, the mode rules, the OIDC sign-in, the route table, cross-site probes, headers and cookies,
#   roles over SWP, and secrets in logs.
# - It adds performance limits.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

check toolchain.idp -- bash "$C/toolchain.sh"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test, e2e and
# web.unit checks; these lines stop them from being deleted, renamed or ignored. The store is past
# version 1, so gate 11 requires store_creates_and_migrates_schema in place of
# store_creates_schema_v1.
check tests.required -- bash "$C0/require-rust-tests.sh" \
  inventory_validates_targets inventory_provisions_dev_targets roles_follow_verified_email_grants \
  login_sessions_are_hashed_and_expire oidc_pkce_s256_vector oidc_id_token_checks \
  oidc_jwks_refetch_is_rate_limited oidc_login_flows_are_single_use oidc_discovery_checks \
  every_route_denies_unauthenticated_access request_checks_follow_sec_fetch_site \
  swp_open_join_resume_follow_ownership_and_roles dialer_reads_the_inventory config_login_mode_tables \
  config_targets_skip_secrets
check e2e.required -- bash "$C/e2e-required.sh"
check web.unit-required -- bash "$C/web-unit-required.sh"
check control.deps -- bash "$C/control-deps.sh"

# Black-box behaviour, from the scripts beside this file.
check inventory.cli -- bash "$C/inventory.sh"
check serve.modes -- bash "$C/modes.sh"
check auth.oidc -- bash "$C/oidc.sh"
check auth.routes -- bash "$C/routes.sh"
check web.csrf -- bash "$C/csrf.sh"
check web.headers -- bash "$C/headers.sh"
check access.roles -- bash "$C/access.sh"
check hygiene.login -- bash "$C/hygiene.sh"

# Performance on the reference machine: opening a session in login mode (the cookie, the roles and
# the inventory in the path), and an API request's session lookup. The earlier gates' limits still
# apply through those gates.
measure login --timeout 600 -- bash "$C/perf.sh"
metric login login_open_p50 .open_ms.p50 le 70 ms "T4: SSH < 0.5 s on a LAN; gate 09's dev-mode limit, which measured 23.5 ms"
metric login api_targets_p50 .targets_ms.p50 le 5 ms "none: a session lookup and a target query per request"
