#!/usr/bin/env bash
# Gate 07: files and sudo for agents. Run with `just gate`. Gate 00 builds the release binaries
# and runs every Rust and web test, and gate 06 checks the OpenAPI document (its checker covers
# the file routes and the sudo fields). This gate adds required-test lists, black-box checks of
# fs_read, fs_write and its edits, sudo jobs through a fake sudo and the secret's hygiene, the
# agent guide, and performance limits.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

check toolchain.fs -- bash -c 'test -x "$(dirname "$(readlink -f "$(command -v sshd)")")/../libexec/sftp-server" &&
  command -v sha256sum && command -v base64 && command -v od && command -v dd && command -v timeout &&
  command -v stat'

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test; these
# lines stop them from being deleted, renamed or ignored.
check tests.required -- bash "$C0/require-rust-tests.sh" sftp_client_round_trips fs_edit_semantics \
  fs_text_window secret_mask_across_windows sudo_script_builds_the_command_line api_validates_fs_requests \
  api_validates_sudo_fields config_sudo_and_secrets secrets_stay_out_of_debug_output cli_fs_output_and_exit_codes

# Black-box behaviour.
check fs.read -- bash "$C/fs-read.sh"
check fs.write -- bash "$C/fs-write.sh"
check fs.edit -- bash "$C/fs-edit.sh"
check sudo.run -- bash "$C/sudo.sh"
check sudo.secret -- bash "$C/sudo-secret.sh"
check guide.snippet -- bash "$C/guide.sh"

# Performance on the reference machine.
measure fs --timeout 600 -- bash "$C/fs-perf.sh"
metric fs fs_read_warm_p50 .read_ms.p50 le 60 ms "none for files; closest: a warm salsa exec ≤ 150 ms"
metric fs fs_read_warm_p95 .read_ms.p95 le 120 ms "none for files; closest: a warm salsa exec ≤ 150 ms"
metric fs fs_edit_warm_p50 .edit_ms.p50 le 100 ms "none for files; closest: a warm salsa exec ≤ 150 ms"
metric fs fs_read_16mib_ms .read_16mib_ms le 500 ms "none: a 16 MiB file read whole and hashed, at russh's rate"
metric fs sudo_exec_warm_p50 .sudo_exec_ms.p50 le 80 ms "target: a warm salsa exec ≤ 150 ms, plus the prompt's answer"

