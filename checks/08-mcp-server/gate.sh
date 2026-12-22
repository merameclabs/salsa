#!/usr/bin/env bash
# Gate 08: MCP server for shell and files. Run with `just gate`. Gate 00 builds the release
# binaries and runs every Rust and web test. This gate adds required-test lists, JSON-RPC probes of
# the MCP endpoint and of `salsa mcp` (the protocol, every tool, execute-once, lanes, wait caps and
# progress, dropped streams), the MCP conformance suite's applicable server scenarios, and
# performance limits.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

check toolchain.mcp -- bash -c 'node -e "process.exit(Number(process.versions.node.split(\".\")[0]) >= 20 ? 0 : 1)" &&
  node --version && npm --version && python3 -I -c "import jsonschema"'

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test; these
# lines stop them from being deleted, renamed or ignored.
check tests.required -- bash "$C0/require-rust-tests.sh" mcp_validates_headers_and_meta \
  mcp_tool_definitions_follow_the_rules mcp_tool_arguments_match_rest mcp_results_render_lines_and_bodies \
  mcp_execute_once_rules config_mcp_clients mcp_proxy_builds_headers mcp_proxy_relays_answers

# Black-box behaviour.
check mcp.protocol -- bash "$C/protocol.sh"
check mcp.tools -- bash "$C/tools.sh"
check mcp.retry -- bash "$C/retry.sh"
check mcp.lanes -- bash "$C/lanes.sh"
check mcp.waits -- bash "$C/waits.sh"
check mcp.cancel -- bash "$C/cancel.sh"
check mcp.stdio -- bash "$C/stdio.sh"
check mcp.conformance --timeout 600 -- bash "$C/conformance.sh"

# Performance on the reference machine.
measure mcp --timeout 300 -- bash "$C/perf.sh"
metric mcp mcp_run_warm_p50 .run_ms.p50 le 80 ms "none for MCP; closest: gate 05's warm salsa exec ≤ 150 ms"
metric mcp mcp_run_warm_p95 .run_ms.p95 le 150 ms "none for MCP; closest: gate 05's warm salsa exec ≤ 150 ms"
