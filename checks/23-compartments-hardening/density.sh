#!/usr/bin/env bash
# Gate 23's measure: S7 for SSH. `salsa-dev bench density --sessions 40` runs a release salsa serve
# alone in a delegated cgroup (memory and pids; cpu isn't needed here), so each session has a cgroup
# whose memory.stat, pids.peak and memory.events the bench reads. It prints one JSON object:
# sessions, edge_pss_per_session_mb, terminal_session_pss_mb and agent_session_pss_mb
# ({p50, p99, max}), relay ({sessions, mb, seconds, cpu_seconds, vcpu_per_gbps}), and heavy
# ({terminal, agent}: {anon_peak_mib, pids_peak, oom_kills}).
set -euo pipefail
source "$REPO_ROOT/checks/23-compartments-hardening/lib.sh"
trap remove_cgroup EXIT

make_cgroup
"$DEV" bench density --bin "$W/salsa-in-cgroup" --cgroup-dir "$CG" --sessions 40 --json
