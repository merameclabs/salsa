#!/usr/bin/env bash
# Gate 23: Compartments hardening: process sandboxes, per-session uids and density. Run with
# `just gate`.
# - Gate 00 builds the release binaries and runs every Rust test, this gate's included. Every
#   earlier gate's checks run with every process sandboxed, which is the broadest proof that the
#   profiles take nothing a process needs.
# - This gate adds:
#   - the required-test lists;
#   - the live sandboxes as /proc and the log show them, with each profile's digest matched to
#     `salsa-dev sandbox`'s;
#   - what each profile's Landlock allows and denies, and its seccomp tripwires, through
#     `salsa-dev sandbox`;
#   - session classes: [cgroups]' refusals, defaults and overrides, throttling, and an OOM kill;
#   - [compartments]' refusals, as this user and as root in a user namespace;
#   - S7 for SSH on the reference machine: PSS per session, vCPU per Gbps relayed, and the heavy
#     work's peaks against the class defaults.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test; these
# lines stop them from being deleted, renamed or ignored. The last four are earlier gates' tests
# that this gate's work changed.
check tests.required -- bash "$C0/require-rust-tests.sh" sandbox_profiles_follow_the_tables \
  edge_profile_keeps_out_of_keys cgroups_config_is_checked compartments_config_is_checked \
  session_classes_set_cgroup_limits adapter_uids_are_allocated_and_freed \
  adapter_seccomp_table ipc_channels_check_versions supervisor_cgroup_setup supervisor_spawns_and_reaps_adapters

# Black-box behaviour, from the scripts beside this file. Each sandbox script checks the keys
# process, the dialer, the edge and the supervisor in that order, and prints `ok: PROCESS` after
# each.
check sandbox.live --timeout 300 -- bash "$C/sandbox-live.sh"
check sandbox.denials --timeout 300 -- bash "$C/denials.sh"
check sandbox.tripwires --timeout 300 -- bash "$C/tripwires.sh"
check cgroups.classes --timeout 600 -- bash "$C/cgroups.sh"
check compartments.refusals --timeout 300 -- bash "$C/compartments.sh"

# Performance on the reference machine: S7 for SSH. T5 is lean RDP's target, the closest the plan
# gives for SSH sessions; the peaks hold the class defaults to at least twice what the heavy work
# uses.
measure density --timeout 900 -- bash "$C/density.sh"
metric density density_sessions .sessions ge 40 sessions "S7: terminal and agent sessions held at once, each"
metric density terminal_pss_p50 .terminal_session_pss_mb.p50 le 14 MB "T5: PSS ≤ 14 MB at p50 (lean RDP; the closest target for SSH). Expected about 10"
metric density terminal_pss_p99 .terminal_session_pss_mb.p99 le 20 MB "T5: PSS ≤ 20 MB at p99"
metric density agent_pss_p50 .agent_session_pss_mb.p50 le 14 MB "T5: PSS ≤ 14 MB at p50. Expected about 6"
metric density agent_pss_p99 .agent_session_pss_mb.p99 le 20 MB "T5: PSS ≤ 20 MB at p99"
metric density vcpu_per_gbps .relay.vcpu_per_gbps le 3.0 vCPU/Gbps "T5: ≤ 3 vCPU per Gbps relayed. Expected about 1"
metric density terminal_anon_peak .heavy.terminal.anon_peak_mib le 64 MiB "none: half of [cgroups.terminal]'s 128 MiB default. Expected about 4"
metric density agent_anon_peak .heavy.agent.anon_peak_mib le 128 MiB "none: half of [cgroups.agent]'s 256 MiB default. Expected about 33"
metric density terminal_pids_peak .heavy.terminal.pids_peak le 16 tasks "none: half of pids_max's default 32. Expected 6"
metric density agent_pids_peak .heavy.agent.pids_peak le 16 tasks "none: half of pids_max's default 32. Expected 5"
metric density oom_kills '.heavy.terminal.oom_kills + .heavy.agent.oom_kills' le 0 kills "none: the heavy work fits its class's defaults"
