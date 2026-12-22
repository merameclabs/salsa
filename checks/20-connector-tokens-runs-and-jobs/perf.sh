#!/usr/bin/env bash
# Gate 20's bench, on a release salsa serve in login mode with the test IdP and sshd. alice mints a
# connector token for every tool on dev-ssh, opens a session and runs a job to its end. Then:
# - connector_run_ms: 50 MCP shell_run calls of `true` with the token, each with a call_id of its
#   own, on one kept-alive HTTPS connection, after 5 to warm up (gate 19's oauth.py bench-run);
# - job_poll_ms: 50 wait_event calls with timeout_ms 0 on the ended job, on one kept-alive
#   connection, after 5 to warm up (conn.py bench-poll).
# It prints one JSON object: {"connector_run_ms": {"p50", "p95", "max", "n"}, "job_poll_ms": {…}}.
set -euo pipefail
source "$REPO_ROOT/checks/20-connector-tokens-runs-and-jobs/lib.sh"
trap cleanup19 EXIT

conn_env
mint perf "$ALICE" perf shell_run,shell_write,fs_read,fs_write,wait_event dev-ssh
T=$CT
opj open tool --token "$T" session_open '{"target": "dev-ssh", "open_key": "perf"}'
ok_tool open
H=$(jqr open .sc.handle)
opj job tool --token "$T" shell_run "{\"handle\": \"$H\", \"cmd\": \"echo perf\", \"login\": false}"
jqe job '.status == 200 and .sc.status == "exited"'
J=$(jqr job .sc.job)
op bench-run --token "$T" --handle "$H" --count 5 >"$W/warm.json" 2>"$W/warm.err" ||
  fail "the run warm-up failed: $(tail -c 400 "$W/warm.err")"
op bench-run --token "$T" --handle "$H" --count 50 >"$W/run.json" 2>"$W/run.err" ||
  fail "bench-run failed: $(tail -c 400 "$W/run.err")"
cn bench-poll --token "$T" --handle "$H" --job "$J" --count 5 >"$W/pwarm.json" 2>"$W/pwarm.err" ||
  fail "the poll warm-up failed: $(tail -c 400 "$W/pwarm.err")"
cn bench-poll --token "$T" --handle "$H" --job "$J" --count 50 >"$W/poll.json" 2>"$W/poll.err" ||
  fail "bench-poll failed: $(tail -c 400 "$W/poll.err")"
jq -cs '{connector_run_ms: .[0].bearer_run_ms, job_poll_ms: .[1].job_poll_ms}' "$W/run.json" "$W/poll.json"
