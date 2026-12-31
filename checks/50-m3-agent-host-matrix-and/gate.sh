#!/usr/bin/env bash
# Gate 50: M3 agent host matrix and milestone review. Run with `just gate`.
# Line types: tools/checks/gatelib.sh.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, the new Rust ones
#   included. This gate then runs S8 on the reference machine: real Claude Code (nixpkgs' 2.1.308,
#   as $SALSA_CLAUDE) driven by a scripted model, the MCP TypeScript SDK's client (1.32.2) through
#   salsa mcp's 2025-11-25 front, and the Agents SDK's MCPServerStdio (0.20.0), each through a tap
#   that logs every line, against `salsa serve --dev`, gate 30's fake desktops and gate 05's sshd.
#   Then it checks the S8 record and the guide's table of it, and measures `step` under parallel calls and
#   image tokens per step.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required Rust tests exist as real tests that aren't ignored. They run in 00.rust.test.
check tests.required -- bash "$C0/require-rust-tests.sh" \
  front_negotiates_2025_11_25_and_2025_06_18 front_answers_initialize_from_server_discover \
  front_refuses_a_second_initialize front_sends_client_info_and_only_elicitation_upstream \
  front_answers_ping_and_unserved_methods_itself front_strips_2026_only_result_members \
  front_asks_each_input_request_once front_resends_the_state_alone_while_pending \
  front_stops_after_150_rounds front_omits_mode_for_2025_06_18_forms \
  front_ends_a_cancelled_calls_loop front_takes_a_link_declined_at_once_for_a_cancel the_python_sdks_default_name_waits_at_most_4_seconds \
  an_mcp_client_row_overrides_a_built_in_cap

# The pinned hosts: $SALSA_CLAUDE is Claude Code 2.1.308 and off PATH; the lock gives
# @modelcontextprotocol/sdk 1.32.2; the dev shell has openai-agents 0.20.0 and mcp 2.2.0.
check s8.hosts-env -- bash "$C/hosts-env.sh"

# The 2025-11-25 front, with exact lines and no SDK.
check s8.front --timeout 600 -- bash "$C/front.sh"

# S8's scenarios on each host the reference machine runs: images, retry, approval, revoke, timeout
# and, for Claude Code, smoke and parallel. The judge reads the tap's log, the scripted model's log
# and the fake desktops' input logs.
check s8.claude-code --timeout 900 -- bash "$C/hosts.sh" claude-code
check s8.ts-sdk --timeout 600 -- bash "$C/hosts.sh" ts-sdk
check s8.agents-sdk --timeout 600 -- bash "$C/hosts.sh" agents-sdk
# Codex 0.163.0, of the same nixpkgs: 1.0 GB with what it needs, so neither the dev shell nor a check
# fetches it, and the line fails with how to, once, on a machine that hasn't.
check s8.codex --timeout 300 -- bash "$C/hosts.sh" codex

# The S8 record, and docs/agent-reference.md's Tested hosts table of it.
check s8.record -- python3 -I "$C/s8.py" check-record "$REPO_ROOT/docs/reports/s8.json"
check m3.report -- python3 -I "$C/report.py"

# `step` under parallel calls and image tokens per step. Both are counts, not timings: the limits
# are the plan's bar and the exact expected count.
measure s8 --timeout 900 -- bash "$C/measure.sh"
metric s8 step_correct .parallel.correct_ratio ge 0.99 ratio "S8: step handled correctly >= 99% of the time under parallel calls; expected 1.0"
metric s8 step_calls .parallel.calls ge 300 calls "the step-bearing calls the parallel scenario judged (100 acts, 100 resends, 100 observes)"
metric s8 tokens_median .tokens.claude_median_per_turn le 1259 tokens "S8: gate on median image tokens per step (no number in the plan); one 1229x768 image (a 1280x800 screen in the default 1366x768 profile) is ceil(w*h/750) = 1,259"
