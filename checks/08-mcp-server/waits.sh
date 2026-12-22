#!/usr/bin/env bash
# mcp.waits: wait caps and progress, with one configured client whose waits are capped at 2 s.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap jobs_cleanup EXIT
mcp_env "$(printf '[[mcp.client]]\nname = "salsa-gate-short"\nmax_wait_ms = 2000\n')"
probe waits
