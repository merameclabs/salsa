#!/usr/bin/env bash
# mcp.tools: every tool end to end on a test sshd, results and errors, and the log at debug level.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap jobs_cleanup EXIT
export RUST_LOG=debug
mcp_env
probe tools
