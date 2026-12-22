#!/usr/bin/env bash
# Gate 06: interactive shell jobs, queueing and the OpenAPI contract. Run with `just gate`. Gate
# 00 builds the release binaries and runs every Rust and web test; this gate adds required-test
# lists, black-box checks of tty jobs and their screens, of queueing beyond max_sessions and of
# the OpenAPI document against the live API, and performance limits.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

check toolchain.tty -- bash -c 'command -v script && script --version && command -v stty && command -v htop &&
  command -v vim && python3 -I -c "import openapi_spec_validator, jsonschema, referencing"'

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test; these
# lines stop them from being deleted, renamed or ignored.
check tests.required -- bash "$C0/require-rust-tests.sh" api_validates_tty_and_view config_max_sessions \
  openapi_lists_every_route tty_script_round_trips_arguments tty_screen_from_output \
  cli_screen_and_queued_output

# Black-box behaviour.
check tty.screen -- bash "$C/tty.sh"
check tty.programs -- bash "$C/tty-programs.sh"
check tty.survive -- bash "$C/tty-survive.sh"
check jobs.queue -- bash "$C/queue.sh"
check jobs.queue-default -- bash "$C/queue-default.sh"
check openapi.valid -- python3 -I "$C/openapi.py" validate api/openapi.json
check openapi.live -- bash "$C/openapi.sh"

# Performance on the reference machine.
measure tty --timeout 600 -- bash "$C/tty-perf.sh"
metric tty tty_screen_p50 .screen_ms.p50 le 50 ms "target: a TUI reads back as a screen; a warm salsa exec is ≤ 150 ms"
metric tty tty_screen_p95 .screen_ms.p95 le 100 ms "target: a TUI reads back as a screen; a warm salsa exec is ≤ 150 ms"
metric tty tty_replay_ms .replay_ms le 1000 ms "a 7.9 MB tty spool rebuilt after an adapter kill; closest: T4, SSH open < 0.5 s"
# How fast a shutdown is with a queued request waiting. jobs.queue checks what
# happens; its two limits are here, where the machine is quiet. After every check line: a check
# after a measure runs on main only.
measure queue-stop --timeout 300 -- bash "$C/queue-stop.sh"
metric queue-stop queue_stop_ms .stop_ms le 2000 ms "salsa serve has exited within 2 s of SIGTERM, with two jobs running and a queued request waiting; the slowest of 3 rounds"
metric queue-stop queue_stop_exec_ms .exec_ms le 2500 ms "the waiting queued salsa exec has returned 75 within 2.5 s of SIGTERM; the slowest of 3 rounds"

