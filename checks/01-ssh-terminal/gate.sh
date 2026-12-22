#!/usr/bin/env bash
# Gate 01: SSH terminal, thin slice. Run with `just gate`.
# Gate 00 builds the release binaries and runs every Rust and e2e test; this gate adds
# black-box checks, required-test lists and performance limits.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
DEV="$REPO_ROOT/target/release/salsa-dev"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"

check toolchain.ssh -- bash -c 'command -v sshd && command -v ssh && command -v ssh-keygen'
check tests.required -- bash "$C0/require-rust-tests.sh" config_rejects_unknown_keys \
  ipc_version_mismatch_is_rejected ipc_large_messages_are_chunked \
  adapter_exits_when_client_disconnects adapter_crash_reports_adapter_failed \
  ssh_session_lifecycle ssh_host_key_mismatch_refuses_before_auth ssh_unknown_target \
  ssh_exit_status_propagates
check e2e.required -- bash "$C/e2e-required.sh"
check swp.vectors -- bash "$C0/vectors-cover.sh" --min-total 33 --min-invalid 10 \
  0:Open 0:Opened 0:Close 0:Closed 3:Input 3:Resize 3:Output
check ssh.hostkey -- bash "$C/hostkey.sh"
check ssh.adapter-lifecycle -- bash "$C/adapter-lifecycle.sh"

measure bench --timeout 900 -- "$DEV" bench ssh --json
metric bench open_p50 .open_ms.p50 le 300 ms "T4: SSH < 0.5 s on a LAN"
metric bench echo_p50 .echo_ms.p50 le 3.0 ms "T3: RTT + 2 ms"
metric bench echo_p95 .echo_ms.p95 le 6.0 ms "T3"
metric bench flood .flood_mb_s ge 40 MB/s "64 MB of base64 through the session"
metric bench adapter_pss .adapter_pss_mb le 16 MB "T5: lean session PSS ≤ 14 MB at p50"
metric bench edge_pss .edge_pss_mb le 48 MB "edge with one idle session"
metric bench orphans .orphans le 0 count "adapters alive 3 s after their sessions closed"

