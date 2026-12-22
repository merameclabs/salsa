#!/usr/bin/env bash
# Gate 12: Tickets and proof of possession. Run with `just gate`.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, this gate's ticket
#   tests included.
# - This gate adds required-test lists, the vectors, and black-box checks, through curl and
#   `salsa-dev ticket`, of the hand-off, the ticketed handshake and attachments.
# - It adds a performance limit on the ticket path.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test, e2e and
# web.unit checks; these lines stop them from being deleted, renamed or ignored. The second half are
# earlier gates' tests that tickets changed.
check tests.required -- bash "$C0/require-rust-tests.sh" ticket_paseto_v4_vectors ticket_claims_are_checked \
  ticket_keys_rotate_hourly launch_codes_are_single_use pop_vectors_verify launch_routes_follow_the_rules \
  swp_handshake_needs_a_ticket_and_a_proof swp_attachment_follows_the_ticket \
  swp_handshake_version_negotiation swp_first_frame_deadline swp_heartbeat_timeout serve_graceful_shutdown \
  ssh_session_lifecycle ssh_unknown_target ssh_host_key_mismatch_refuses_before_auth term_late_join_full_diff \
  term_resume_from_acked_seq term_resume_falls_back_to_full swp_open_join_resume_follow_ownership_and_roles \
  every_route_denies_unauthenticated_access request_checks_follow_sec_fetch_site
check e2e.required -- bash "$C/e2e-required.sh"
check web.unit-required -- bash "$C/web-unit-required.sh"
check tickets.vectors -- bash "$C/vectors.sh"

# Black-box behaviour, from the scripts beside this file.
check tickets.handoff -- bash "$C/handoff.sh"
check tickets.handshake -- bash "$C/handshake.sh"
check tickets.attach -- bash "$C/attach.sh"

# Performance on the reference machine: the ticket path every open pays. The earlier gates' open
# metrics include it too.
measure tickets --timeout 300 -- bash "$C/perf.sh"
metric tickets ticket_connect_p50 .connect_ms.p50 le 10 ms "T4: SSH < 0.5 s on a LAN; every open pays the ticket path (about 4 ms)"
metric tickets ticket_connect_p95 .connect_ms.p95 le 20 ms "T4: SSH < 0.5 s on a LAN; every open pays the ticket path"
