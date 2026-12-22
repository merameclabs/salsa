#!/usr/bin/env bash
# Gate 08 measurement: 50 warm shell_run calls of `true` through one `salsa mcp`, after 5 warm-up
# calls, each timed from writing the request line to reading its answer (mcp.py perf).
# Prints one JSON object on stdout; everything else goes to stderr.
set -euo pipefail
exec 3>&1 1>&2
source "$GATE_DIR/lib.sh"
trap jobs_cleanup EXIT
mcp_env
probe perf >&3
