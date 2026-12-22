#!/usr/bin/env bash
# mcp.retry: execute-once and steps, counted by the jobs that ran on the target.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap jobs_cleanup EXIT
mcp_env
probe retry
