#!/usr/bin/env bash
# Gate 18: Agent recordings and the history view. Run with `just gate`.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, this gate's included.
# - This gate adds:
#   - the required-test lists, and that the edge still links no terminal engine;
#   - black-box checks of agent recordings (calls and replies byte-exact, job output whole and
#     masked, the transcript cast), of fail_closed for agent sessions, and of the lines endpoint
#     behind gap markers;
#   - how soon agent records are durable, how fast a large job's output is recorded, and how fast
#     the history view answers.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test and e2e
# checks; these lines stop them from being deleted, renamed or ignored. The last two are earlier
# gates' tests that agent recordings changed.
check tests.required -- bash "$C0/require-rust-tests.sh" agent_records_round_trip_and_verify \
  agent_jsonl_export_is_byte_exact agent_cast_is_a_transcript job_output_is_recorded_masked \
  exec_sessions_hold_actions_while_frozen history_replay_rebuilds_skipped_lines agent_sessions_are_recorded \
  agent_calls_are_recorded_byte_exact recording_behind_is_retryable history_lines_follow_access_rules \
  ipc_channels_check_versions recordings_are_created_before_the_adapter
check e2e.required -- bash "$C/e2e-required.sh"

# The edge parses no target bytes: the session's own adapter replays them.
check history.deps -- bash "$C/deps.sh"

# Black-box behaviour, from the scripts beside this file.
check agent.record --timeout 600 -- bash "$C/agent.sh"
check agent.failclosed --timeout 600 -- bash "$C/failclosed.sh"
check history.lines --timeout 600 -- bash "$C/history.sh"

# Performance on the reference machine: agent records become durable promptly, a large job's output
# is recorded whole at speed, and the history view answers promptly.
measure agentrec --timeout 900 -- bash "$C/bench.sh"
metric agentrec agent_durable_p95 .agent_durable_ms.p95 le 1000 ms "the recording RPO SLO (reliability-and-scale.md §6); none set for the local spool (expected about 260, as durable_p95)"
metric agentrec agent_recorded_mb_s .agent_recorded_mb_s ge 20 MB/s "none: job output recorded whole without loss (expected over 50)"
metric agentrec agent_lost .agent_lost le 0 records "no record dropped while a 64 MB job's output is recorded"
metric agentrec history_p95 .history_ms.p95 le 1000 ms "none: the history view opens promptly (expected about 300 after a 15 MB flood)"
