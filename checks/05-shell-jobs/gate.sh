#!/usr/bin/env bash
# Gate 05: shell jobs and `salsa exec`. Run with `just gate`. Gate 00 builds the release binaries
# and runs every Rust and web test; this gate adds required-test lists, black-box checks of the
# REST API, the CLI and the target's spool, and performance limits.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

check toolchain.jobs -- bash -c 'command -v setsid && command -v mkfifo && command -v tail && command -v curl &&
  command -v python3'

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test; these
# lines stop them from being deleted, renamed or ignored.
check tests.required -- bash "$C0/require-rust-tests.sh" api_rejects_missing_or_wrong_token \
  api_rejects_cross_origin api_validates_requests api_open_key_is_idempotent dev_api_file_is_private \
  config_jobs_table job_truncation_head_and_tail job_script_round_trips_arguments \
  job_script_starts_with_default_signals job_spool_cleanup_rules cli_output_and_exit_codes

# Black-box behaviour.
check api.sessions -- bash "$C/api.sh"
check jobs.run -- bash "$C/run.sh"
check jobs.yield -- bash "$C/yield.sh"
check jobs.signals -- bash "$C/signals.sh"
check jobs.survive -- bash "$C/survive.sh"
check jobs.cleanup -- bash "$C/cleanup.sh"

# Performance on the reference machine.
measure exec --timeout 600 -- bash "$C/exec-perf.sh"
metric exec exec_warm_p50 .warm_ms.p50 le 80 ms "target: a warm trivial salsa exec in ≤ 150 ms"
metric exec exec_warm_p95 .warm_ms.p95 le 150 ms "target: a warm trivial salsa exec in ≤ 150 ms"
metric exec exec_cold_p50 .cold_ms.p50 le 400 ms "T4: SSH < 0.5 s on a LAN"
metric exec exec_adapter_pss .adapter_pss_mb le 16 MB "T5: lean session PSS ≤ 14 MB at p50"

