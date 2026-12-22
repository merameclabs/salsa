#!/usr/bin/env bash
# mcp.stdio: salsa mcp, the stdio proxy. It restarts salsa serve in the same state directory,
# and stops the new one itself.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap jobs_cleanup EXIT
mcp_env
probe stdio
