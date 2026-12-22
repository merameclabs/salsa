#!/usr/bin/env bash
# shellcheck disable=SC2154  # NAME_PORT, NAME_LOG and the like come from the helpers' printf -v
# Gate 48's measure: what each adapter adds to a one-click turn, on release builds: salsa serve
# --dev, gate 30's fake desktop at 1920x1080, a 1366x768 image profile, every CPU kept awake (the
# process sleeps on each HTTP request). perf.py prints the JSON.
set -euo pipefail
source "$REPO_ROOT/checks/48-vendor-computer-use-adapters-and/lib.sh"
trap cleanup48 EXIT

fake_start fake >&2
desk_env "$(fake_toml fake "$fake_PORT")" >&2
keep_awake >&2
python3 "$C48/perf.py" --agent-file "$AGENT_FILE" --target fake --warmup 3 --turns 30
let_sleep
