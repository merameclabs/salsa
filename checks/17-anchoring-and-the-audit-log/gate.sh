#!/usr/bin/env bash
# Gate 17: Anchoring, the witness and the audit log. Run with `just gate`.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, this gate's included.
# - This gate adds:
#   - the required-test list;
#   - black-box checks of anchoring, of what the anchors catch, of the witnesses (one down for 40 s
#     under a fail_closed session) and of the audit log;
#   - how soon a durable segment is anchored, and how soon a webhook witness has the anchor.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test check;
# these lines stop them from being deleted, renamed or ignored. The last three are earlier gates'
# tests that anchoring changed.
check tests.required -- bash "$C0/require-rust-tests.sh" merkle_trees_and_proofs_follow_rfc_9162 \
  anchor_messages_encode_exactly anchor_logs_verify_and_name_what_breaks \
  recordings_are_checked_against_their_anchors witness_copies_are_compared_with_the_log \
  anchor_key_signs_only_anchor_messages audit_entries_chain_and_verify anchorer_anchors_what_changed \
  anchorer_resumes_from_its_log witnesses_deliver_every_anchor_in_order config_witness_tables \
  sessions_and_playback_are_audited playback_checks_the_anchors cli_changes_are_audited \
  anchor_cli_verifies_and_compares_witnesses \
  store_creates_and_migrates_schema keys_service_answers_over_its_channel config_rejects_unknown_keys

# Black-box behaviour, from the scripts beside this file.
check anchor.log --timeout 600 -- bash "$C/anchors.sh"
check anchor.tamper --timeout 600 -- bash "$C/tamper.sh"
check anchor.witness --timeout 600 -- bash "$C/witness.sh"
check audit.log --timeout 600 -- bash "$C/audit.sh"

# Performance on the reference machine: every durable segment anchored within the 5 s period, and a
# webhook witness kept up to date.
measure anchor --timeout 600 -- bash "$C/bench.sh"
metric anchor anchor_delay_p95 .anchor_delay_ms.p95 le 7000 ms "security.md §8: Merkle roots every 5 s (expected under 5000)"
metric anchor unanchored .unanchored le 0 segments "every durable segment anchored"
metric anchor witness_delay_p95 .witness_delay_ms.p95 le 1000 ms "none for the witness; it must keep up (expected tens of ms)"
metric anchor unwitnessed .unwitnessed le 0 anchors "the webhook received every anchor"
