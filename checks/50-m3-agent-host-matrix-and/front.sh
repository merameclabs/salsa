#!/usr/bin/env bash
# s8.front: salsa mcp's 2025-11-25 front, with exact lines and no SDK
# (front.py), against `salsa serve --dev` at salsa_edge=debug, whose log shows each request that
# reaches /mcp, and the fake desktop s8-prod (tagged prod, so the policy holds its acts).
set -euo pipefail
# Outside the gate (run by hand), the repository is the one this script is in.
export REPO_ROOT=${REPO_ROOT:-$(git -C "$(dirname "$0")" rev-parse --show-toplevel)}
source "$REPO_ROOT/checks/50-m3-agent-host-matrix-and/lib.sh"
trap cleanup50 EXIT
s8_env
SERVE_LOG=$SALSA_STATE/stderr python3 -I "$C50/front.py"
