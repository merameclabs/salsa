#!/usr/bin/env bash
# mcp.lanes: lanes, timed by the jobs' own start times.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap jobs_cleanup EXIT
mcp_env
probe lanes
