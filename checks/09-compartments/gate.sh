#!/usr/bin/env bash
# Gate 09: Compartments: supervisor, sandboxed adapters, dialer. Run with `just gate`.
# - Gate 00 builds the release binaries and runs every Rust and web test.
# - The earlier gates show that terminals, jobs, files and MCP still work through the new
#   process tree.
# - This gate adds required-test lists and the supervisor's dependency rule.
# - It adds black-box checks of: the process tree, shutdown and crash outcomes, the dialer's
#   destination policy, the adapter's sandbox (/proc, Landlock, the seccomp tripwires, cgroups)
#   and the logs.
# - It adds performance limits.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

check toolchain.sandbox -- python3 -I "$C/kernel.py"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test; these
# lines stop them from being deleted, renamed or ignored.
check tests.required -- bash "$C0/require-rust-tests.sh" ipc_fds_pass_over_seqpacket \
  ipc_channels_check_versions secret_has_no_debug api_token_has_no_debug ssh_key_has_no_debug \
  adapter_seccomp_table supervisor_spawns_and_reaps_adapters supervisor_rejects_bad_requests \
  supervisor_cgroup_setup dialer_policy_table dialer_pins_resolved_addresses config_targets_skip_secrets
check supervisor.deps -- bash "$C/supervisor-deps.sh"

# Black-box behaviour.
check compartments.processes -- bash "$C/processes.sh"
check compartments.shutdown -- bash "$C/shutdown.sh"
check compartments.crash -- bash "$C/crash.sh"
check dialer.policy -- bash "$C/dialer.sh"
check sandbox.proc -- bash "$C/sandbox-proc.sh"
check sandbox.landlock -- bash "$C/landlock.sh"
check sandbox.tripwire -- bash "$C/tripwire.sh"
check sandbox.cgroup -- bash "$C/cgroup.sh"
check hygiene.logs -- bash "$C/logs.sh"

# Performance on the reference machine: the open time with the spawn, sandbox and dial in it, and
# the per-node processes' PSS. The earlier gates' limits (echo, flood, adapter and edge PSS, exec)
# still apply through their own gates.
measure bench --timeout 900 -- "$SALSA_DEV_BIN" bench ssh --json
metric bench open_p50 .open_ms.p50 le 70 ms "T4: SSH < 0.5 s on a LAN; gate 08 measured 30 ms"
metric bench supervisor_pss .supervisor_pss_mb le 10 MB "none: per node, not per session"
metric bench dialer_pss .dialer_pss_mb le 10 MB "none: per node, not per session"
# A denial within 1 s through POST /api/v1/sessions, as a client sees it: the dialer.policy check
# holds the dialer's decision to 1 s beside other checks, and this the whole request, alone.
measure dialer.denial -- bash "$C/dialer.sh" --measure
metric dialer.denial denial_max .denial_ms.max lt 1000 ms "every row of the policy table denied within 1 s"
