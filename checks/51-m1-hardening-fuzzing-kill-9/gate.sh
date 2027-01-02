#!/usr/bin/env bash
# Gate 51: M1 hardening: fuzzing, kill -9 resilience, T3 and T4. Run with
# `just gate`. Line types: tools/checks/gatelib.sh.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, the new ones
#   included: the fuzz corpora's replay, the clean start's and the certificate's tests, and
#   t4-perf.spec.ts.
# - This gate builds the five fuzz targets with cargo fuzz (in target/fuzz) and runs each for 30 s,
#   kills each process of salsa serve's tree with SIGKILL and checks the start after, checks the
#   self-signed certificate, and measures T4 from the click.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test and e2e
# checks.
check tests.required -- bash "$C0/require-rust-tests.sh" \
  fuzz_swp_corpus_replays fuzz_vt_corpus_replays fuzz_rfb_corpus_replays fuzz_gfx_corpus_replays \
  fuzz_rdpdr_corpus_replays \
  a_job_is_recorded_before_its_wrapper_starts \
  sessions_an_unclean_shutdown_left_open_are_closed_at_start \
  the_spool_drops_leftover_temporary_files_at_start leftover_cgroup_directories_are_removed_at_start \
  the_dev_cert_is_valid_397_days_for_server_auth a_dev_cert_with_under_30_days_left_is_renewed \
  a_dev_cert_without_an_expiry_is_renewed a_dev_cert_with_time_left_is_kept \
  the_dev_cert_is_created_once_and_reused
check e2e.required -- bash "$C/e2e-required.sh"

# Fuzzing: salsa-fuzz outside the shipped binaries, its corpus, the cargo fuzz build (ReleaseSafe
# libghostty-vt, target/fuzz, two jobs), and 30 s of each target over its committed corpus and
# regressions, with no finding. Its floor of 2,000 executions in the 30 s is a rate, so the measure
# fuzz.rate below holds each target to it, alone on main. fuzz.check is the build's quick part,
# before a merge: the targets type-checked with the build's flags and build scripts. The smoke is
# deep: main's run of every check has it.
# The build itself (45 to 60 s after a change to a crate the targets use) is a step that the smoke
# and fuzz.rate need (tools/checks/gates.toml): it runs first wherever one of them is to run.
check fuzz.isolated -- bash "$C/fuzz.sh" isolated
check fuzz.corpus -- bash "$C/fuzz.sh" corpus
check fuzz.check --timeout 900 -- bash "$C/fuzz.sh" check
check fuzz.build --timeout 900 -- bash "$C/fuzz.sh" build
check fuzz.smoke --timeout 600 -- bash "$C/fuzz.sh" smoke

# Kill -9 of each process. The session's processes, with the server up; then the tree's, each
# followed by a start on the same state directory and address that must be clean.
check kill9.session --timeout 600 -- bash "$C/kill9-session.sh"
check kill9.tree --timeout 900 -- bash "$C/kill9-tree.sh"

# The self-signed HTTPS certificate: 397 days with serverAuth, kept, renewed.
check tls.dev-cert -- bash "$C/cert.sh"

# T4 from the click: 22 opens of each, the first two left out, every CPU kept awake. The plan's
# targets are LAN targets on the lab rig; these are the reference machine's limits.
measure t4 --timeout 600 -- bash "$C/t4-perf.sh"
metric t4 ssh_first_paint_p50 .ssh_first_paint_ms.p50 le 200 ms "T4: SSH < 0.5 s (LAN, p50); from the click to the terminal's first non-blank paint, expected about 60 ms"
metric t4 ssh_first_paint_p95 .ssh_first_paint_ms.p95 le 400 ms "T4: SSH < 0.5 s (LAN, p50)"
metric t4 krb_first_present_p50 .krb_first_present_ms.p50 le 400 ms "T4: RDP with Kerberos NLA < 1.5 s (LAN, p50); from the click to the first present, through the KDC proxy, expected about 100 ms"
metric t4 krb_first_present_p95 .krb_first_present_ms.p95 le 800 ms "T4: RDP with Kerberos NLA < 1.5 s (LAN, p50)"
metric t4 t4_samples .samples ge 40 opens "20 of each kind"

# The fuzz smoke's floor: each target's executions in 30 s over its committed corpus and
# regressions. A rate, so it is timed alone: beside other checks vt fell below it on unchanged
# code.
measure fuzz.rate --timeout 600 -- bash "$C/fuzz.sh" rate
metric fuzz.rate swp_executions .swp ge 2000 executions "At least 2,000 in 30 s"
metric fuzz.rate vt_executions .vt ge 2000 executions "At least 2,000 in 30 s; about 3,000 on a quiet box"
metric fuzz.rate rfb_executions .rfb ge 2000 executions "At least 2,000 in 30 s"
metric fuzz.rate gfx_executions .gfx ge 2000 executions "At least 2,000 in 30 s; about 5,000 on a quiet box"
metric fuzz.rate rdpdr_executions .rdpdr ge 2000 executions "At least 2,000 in 30 s"
