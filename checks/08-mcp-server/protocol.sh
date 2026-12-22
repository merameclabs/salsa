#!/usr/bin/env bash
# mcp.protocol: the endpoint, JSON-RPC, request metadata and headers, server/discover, tools/list
# and api/mcp-tools.json, and argument failures.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap jobs_cleanup EXIT
mcp_env
probe protocol
