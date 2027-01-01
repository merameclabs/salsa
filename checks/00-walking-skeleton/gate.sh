#!/usr/bin/env bash
# Gate 00: walking skeleton and dev loop. Run with `just gate`.
# This gate is also the global quality bar: it runs every Rust test and every web unit test, for
# all gates. Its builds are setup steps, and each line's areas and needs are in
# tools/checks/discover.py (GATE_00). The browser suite is the checks `e2e` and `e2e.changed`
# (tools/checks/e2e.sh).
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

check devshell -- bash -c '[[ ${SALSA_DEVSHELL:-} == 1 ]]'
check toolchain -- bash "$C/toolchain.sh"

check rust.fmt -- cargo fmt --all --check
# Before every build of a run: the checkout's target/ is swept (tools/sweep/sweep-target, at its
# cap), so that a change that builds the workspace again (a change to Cargo.lock or the
# workspace-hack) loses the copy before it at its next check run. It holds cargo's locks while it
# sweeps, and leaves a target/ that a build is under way in alone.
check target.sweep -- python3 -I "$REPO_ROOT/tools/sweep/sweep-target" --cap-gb 32 "${CARGO_TARGET_DIR:-$REPO_ROOT/target}"
# Before rust.clippy and build.release: the binary embeds web/dist when it is built, so
# the release binary must be built from this run's web client.
check web.install -- npm --prefix web ci --ignore-scripts --no-audit --no-fund
check web.build -- npm --prefix web run build
check rust.clippy --timeout 2400 -- cargo clippy --workspace --all-targets --locked -- -D warnings
# Before rust.test: its tests run SALSA_DEV_BIN, and would otherwise get the previous run's
# binary, or none in a fresh checkout.
# A change's run (`just gate`) builds it incrementally, so that a change to a few
# functions of salsa-edge recompiles those and not the crate, and without LTO across a crate's
# codegen units: that local ThinLTO was 18 s of the edge's 37 s after a one-line edit, and 10 s of
# the salsa binary's 21. A run of every check
# (GATE_SCOPE=main), whose measures time these binaries, and every build outside the checks (the
# deploy's `just release`) do neither. Both settings are in each crate's hash, so the two builds stay
# side by side in target/release, registry crates too, and neither throws the other's away:
# switching only links target/release/salsa to the other one.
# The release profile compiles salsa-edge, and each crate split out of it, as one codegen unit
# (Cargo.toml says why: the idle server's memory). That is minutes of main's build; the incremental build splits them
# into incremental's own 256 units again, so that an edit still recompiles only what it touched.
release_env=() release_args=()
if [[ ${GATE_SCOPE:-main} != main ]]; then
  release_env=(CARGO_PROFILE_RELEASE_INCREMENTAL=true CARGO_PROFILE_RELEASE_LTO=off)
  for crate in salsa-config salsa-dialer salsa-ledger salsa-session salsa-edge; do
    release_args+=(--config "profile.release.package.$crate.codegen-units=256")
  done
fi
check build.release --timeout 2400 -- env "${release_env[@]}" cargo build --release --locked "${release_args[@]}" -p salsa -p salsa-dev -p salsa-client
# Before perf alone (a step that only it needs): the salsa binary with salsa-edge in one unit, as
# the release profile builds it, for perf's idle_pss. The edge's memory is its layout (Cargo.toml
# says why), and split 256 ways it reads ~3.5 MB more than the binary that ships (40.3 to 40.5 MB
# against 36.9 to 37.0): a change's perf would fail where main's passes, or a new process pass
# there that main's run then fails on. In one unit (the edge's compile: about 3 min after a change
# to it, in the runs that hold perf) it reads 37.6 to 38.1. Main's run built that binary above:
# here, cargo finds nothing to do.
check build.perf --timeout 2400 -- env "${release_env[@]}" cargo build --release --locked -p salsa
# Before rust.test and every tests.required line: the test binaries, built once a run, and the
# list of their tests (list-rust-tests.sh says why).
check tests.list --timeout 2400 -- bash "$C/list-rust-tests.sh"
check rust.test --timeout 2400 -- cargo nextest run --workspace --locked --no-fail-fast --retries 0
check rust.doctest --timeout 1200 -- cargo test --workspace --locked --doc
check rust.deny -- bash "$C/deny.sh"
check rust.unsafe-policy -- bash "$C/unsafe-policy.sh"
check tests.required -- bash "$C/require-rust-tests.sh" swp_golden_vectors swp_roundtrip_proptest \
  swp_handshake_version_negotiation swp_first_frame_deadline swp_heartbeat_timeout \
  serve_graceful_shutdown
check tests.no-skips -- bash "$C/no-skipped-tests.sh"

check web.typecheck -- npm --prefix web run typecheck
# Before web.unit and every web.unit-required line: one run of the web unit tests, as `npm test`
# runs them, and its JUnit report in the run's directory (web-unit.sh says why).
check web.unit.junit -- bash "$C/web-unit.sh"
check web.unit -- bash "$C/require-web-tests.sh" --all
check swp.vectors -- bash "$C/vectors.sh"

check serve.blackbox -- bash "$C/serve.sh"
check e2e.skeleton-test -- grep -q "connects and shows the negotiated protocol" web/tests/e2e/skeleton.spec.ts

measure perf --timeout 300 -- bash "$C/perf.sh"
metric perf startup_s .startup_s le 1.0 s "median of 3 starts"
metric perf hello_rtt_p50 .hello.p50 le 2.0 ms "T1: gateway-added p50 < 0.5 ms (lab rig)"
metric perf hello_rtt_p95 .hello.p95 le 5.0 ms "T1: gateway-added p99 < 2 ms (lab rig)"
metric perf idle_pss .idle_pss_mb le 40 MB "idle server"

