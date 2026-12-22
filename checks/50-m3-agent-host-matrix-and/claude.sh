#!/usr/bin/env bash
# Real Claude Code ($SALSA_CLAUDE -p, nixpkgs' 2.1.308) against the scripted model, for the S8
# scenarios named, each then judged by s8.py: hosts.sh claude-code with only those scenarios.
#
#   claude.sh SCENARIO...   smoke, images, retry, approval, revoke, timeout, parallel
set -euo pipefail
# Outside the gate (run by hand), the repository is the one this script is in.
export REPO_ROOT=${REPO_ROOT:-$(git -C "$(dirname "$0")" rev-parse --show-toplevel)}
[[ $# -gt 0 ]] || { echo "usage: claude.sh SCENARIO..." >&2; exit 2; }
exec bash "$REPO_ROOT/checks/50-m3-agent-host-matrix-and/hosts.sh" claude-code "$@"
