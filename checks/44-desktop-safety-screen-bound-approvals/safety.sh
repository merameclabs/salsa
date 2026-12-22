#!/usr/bin/env bash
# Gate 44, through agent44.py's `safety` scenario, on the scene desktop: an
# act with model_safety on an untagged target is held (held by model_safety, The model flagged…;
# policies allow, model_safety), runs nothing; confirmed, it runs and acknowledged is its checks; one
# without model_safety runs at once with acknowledged null; declined, policy_denied; REST's is
# policy_denied (403), and REST's results carry acknowledged null; malformed lists are
# invalid_request on MCP and REST; on prod the policy's hold keeps its policies, model_safety last.
set -euo pipefail
source "$REPO_ROOT/checks/44-desktop-safety-screen-bound-approvals/lib.sh"
trap cleanup43 EXIT

scenes_env
scenario44 safety --target scenes --prod scenes-prod --log "$S_LOG" --control "$S_FIFO"
