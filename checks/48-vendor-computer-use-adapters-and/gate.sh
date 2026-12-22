#!/usr/bin/env bash
# Gate 48: vendor computer-use adapters and the Python SDK. Run with `just gate`.
# Line types: tools/checks/gatelib.sh.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, the new Rust
#   ones included. This gate runs the Python SDK's own toolchain (generation, ruff, mypy, pytest, a
#   wheel), then black-box checks: REST's Salsa-Resumed, `salsa sandbox`, and each vendor's example
#   loop replayed by the fake vendor (vendor.py) through the vendor's pinned SDK against
#   `salsa serve --dev` and gate 30's fake desktop, whose input log shows what reached it; then a
#   measure of what each adapter adds to a turn.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"
SDK="$REPO_ROOT/sdk/python"

# Required Rust tests exist as real tests that aren't ignored. They run in 00.rust.test.
check tests.required -- bash "$C0/require-rust-tests.sh" \
  rest_results_say_resumed_once sandbox_values_come_from_stdin_lines \
  sandbox_header_flags_take_names_alone

# The SDK's toolchain: the dev shell's pinned vendor SDKs, the generated REST
# client, lint, types, the tests (none skipped; the required ones ran) and an offline wheel.
check sdk.env -- bash "$C/env.sh"
check sdk.generated -- python3 -I "$SDK/gen.py" --check "$REPO_ROOT/api/openapi.json" \
  "$SDK/src/salsa_sdk/api.py"
check sdk.lint -- bash -c 'cd "$1" && ruff check . && ruff format --check .' _ "$SDK"
check sdk.types -- bash -c 'cd "$1" && mypy' _ "$SDK"
check sdk.tests --timeout 600 -- bash "$C/sdk-tests.sh"
check sdk.package -- bash "$C/package.sh"

# Black-box behaviour, from the scripts beside this gate.
check rest.resumed --timeout 600 -- bash "$C/resumed.sh"
check cli.sandbox --timeout 600 -- bash "$C/sandbox-cli.sh"
check loops.claude --timeout 600 -- bash "$C/loops.sh" claude
check loops.lease --timeout 600 -- bash "$C/loops.sh" lease
check loops.openai --timeout 600 -- bash "$C/loops.sh" openai
check loops.gemini --timeout 600 -- bash "$C/loops.sh" gemini
check loops.confirm --timeout 600 -- bash "$C/loops.sh" confirm

# Performance on the reference machine: release builds, salsa serve --dev, gate 30's fake desktop
# at 1920x1080 with a 1366x768 image profile, every CPU kept awake. A turn's overhead is its wall
# time less the time inside HTTP requests to Salsa (Salsa.http_seconds).
measure overhead --timeout 900 -- bash "$C/perf.sh"
metric overhead claude_overhead_p50 .claude.p50 le 20 ms "T9: observe-after-act <= settle + 100 ms at p50; the adapter's share of a one-click turn. Expected about 5"
metric overhead claude_overhead_p95 .claude.p95 le 50 ms "T9, as above"
metric overhead openai_overhead_p50 .openai.p50 le 20 ms "T9, as above"
metric overhead openai_overhead_p95 .openai.p95 le 50 ms "T9, as above"
metric overhead gemini_overhead_p50 .gemini.p50 le 20 ms "T9, as above (its results each carry the screen)"
metric overhead gemini_overhead_p95 .gemini.p95 le 50 ms "T9, as above"
metric overhead overhead_samples .samples ge 30 turns "the fewest turns any adapter measured"
