#!/usr/bin/env bash
# mcp.cancel: dropped streams and shutdown. It stops salsa serve itself.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap jobs_cleanup EXIT
mcp_env
probe cancel
