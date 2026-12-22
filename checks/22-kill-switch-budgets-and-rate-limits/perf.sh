#!/usr/bin/env bash
# Gate 22's bench, on a release salsa serve in login mode with the test IdP and sshd, and [limits]
# calls_per_minute = 100000. Alice mints a connector token for shell_run, shell_write and wait_event
# on dev-ssh and lab-ssh. Then agents22.py bench-kill, after 3 trials to warm up:
# - kill_ms: 100 trials, each killed through agent_kill (POST /api/v1/me/agents/{id}/kill) as
#   alice, then lifted through agent_lift (POST /api/v1/me/agents/{id}/lift);
# - kill_cli_ms: 30 trials, each killed with `salsa agent kill`, then lifted with `salsa agent lift`.
# Each trial opens a session on dev-ssh with `sleep 600` running in it, and leaves a detached
# `sleep 600` on lab-ssh (its session closed), which a kill session must stop. A trial's time runs
# from sending the kill until both its answer is in and no process of either job is live.
# It prints one JSON object: {"kill_ms": {"p50", "p95", "p99", "max", "n"}, "kill_cli_ms": {…}}.
set -euo pipefail
source "$REPO_ROOT/checks/22-kill-switch-budgets-and-rate-limits/lib.sh"
trap cleanup22 EXIT

STATE=$W/login
conn_env "$(printf '[limits]\ncalls_per_minute = 100000\n')"
mint perf "$ALICE" perf shell_run,shell_write,wait_event dev-ssh,lab-ssh
T=$CT
TP=$(tp "$CT_ID" "$AU")
a22 bench-kill --token "$T" --cookie="$ALICE" --agent "$TP" --via page --count 3 >"$W/warm.json" 2>"$W/warm.err" ||
  fail "the warm-up failed: $(tail -c 400 "$W/warm.err")"
a22 bench-kill --token "$T" --cookie="$ALICE" --agent "$TP" --via page --count 100 >"$W/page.json" 2>"$W/page.err" ||
  fail "bench-kill through the page failed: $(tail -c 400 "$W/page.err")"
a22 bench-kill --token "$T" --agent "$TP" --via cli --count 30 --salsa "$SALSA_BIN" --state-dir "$STATE" \
  >"$W/cli.json" 2>"$W/cli.err" || fail "bench-kill through the CLI failed: $(tail -c 400 "$W/cli.err")"
jq -cs '{kill_ms: .[0].kill_ms, kill_cli_ms: .[1].kill_cli_ms}' "$W/page.json" "$W/cli.json"
