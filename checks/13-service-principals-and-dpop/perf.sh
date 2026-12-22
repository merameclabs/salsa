#!/usr/bin/env bash
# Gate 13's measurement: the agent auth path on `salsa serve --dev` with no target. `salsa-dev agent
# bench` runs 5 warm-up samples, then 50, each from a fresh connection through POST /oauth/token and
# a GET /api/v1/sessions with a proof, to its answer. Prints its JSON on stdout; everything else
# goes to stderr.
set -euo pipefail
exec 3>&1 1>&2
source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"
DEV=${SALSA_DEV_BIN:-$REPO_ROOT/target/release/salsa-dev}
trap 'salsa_stop || true' EXIT
salsa_start
AF=$SALSA_STATE/dev-agent.json
[[ -f $AF ]] || fail "salsa serve --dev wrote no $AF"
"$DEV" agent bench --agent-file "$AF" --count 5 >/dev/null || fail "the warm-up failed"
"$DEV" agent bench --agent-file "$AF" --count 50 >&3
