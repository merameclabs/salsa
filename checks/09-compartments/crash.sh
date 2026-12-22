#!/usr/bin/env bash
# Gate 09: failure outcomes. kill -9 of the dialer makes salsa serve log it, stop everything and
# exit non-zero within 2 s. kill -9 of salsa serve takes the edge, the dialer and every adapter
# with it within 2 s. kill -9 of the edge: salsa serve logs it and starts another edge within 5 s,
# which adopts the person's terminal session, the agent's ssh session and an agent run's (their
# adapters live on), and the run's runner (an agent run's runner survives an edge restart: the same
# process, adopted, goes on); the sixth death within 10 minutes stops everything, the runner too,
# as the dialer's does.
set -euo pipefail
source "$REPO_ROOT/checks/09-compartments/lib.sh"
VENDOR=""
crash_cleanup() {
  if [[ -n $VENDOR ]]; then kill "$VENDOR" 2>/dev/null || true; fi
  jobs_cleanup
}
trap crash_cleanup EXIT

with_sessions() { # sets TREE, E and D
  hold_terminal T 30000
  api POST /sessions '{"target":"dev-ssh"}'
  expect 201
  E=$(tree_role edge)
  D=$(tree_role dialer)
  [[ -n $E && -n $D ]] || fail "salsa serve has no edge or no dialer child"
  mapfile -t TREE < <(
    echo "$SALSA_PID"
    children "$SALSA_PID"
  )
}

ends_failed() { # WHAT LOG_REGEX: salsa serve exits non-zero within 2 s, and the tree goes
  local pid=$SALSA_PID t0 rc=0
  t0=$(mono_ms)
  while alive "$pid" && (($(mono_since "$t0") < 2000)); do sleep 0.01; done
  if alive "$pid"; then fail "salsa serve was still running 2 s after $1"; fi
  wait "$pid" || rc=$?
  SALSA_PID=""
  ((rc != 0)) || fail "salsa serve exited 0 after $1; want a failure"
  gone_within 1000 "${TREE[@]}" || fail "processes of the tree outlived $1: ${TREE[*]}"
  log_has "$2" || fail "the log has no line matching '$2' after $1"
}

# `METHOD PATH BODY [CURL ARGS...]` as --dev's user, as the app's page sends it: the body to $RESP,
# the status to HTTP_STATUS.
as_dev() {
  local m=$1 p=$2 body=$3
  shift 3
  HTTP_STATUS=$(curl -sS -k -o "$RESP" -w '%{http_code}' -X "$m" -H 'Sec-Fetch-Site: same-origin' \
    -H 'Content-Type: application/json' "$@" --data-binary "$body" "$API$p") || fail "curl $m $p failed"
}

# An agent run on dev-ssh on the fake vendor (checks/app/vendor.py), whose model thinks (its first
# answer held): it opens its session, then waits. Sets RUNNER, its runner's pid.
with_run() {
  local key
  key="sk-ant-gate-$(od -An -N12 -tx1 /dev/urandom | tr -d ' \n')"
  python3 -I "$REPO_ROOT/checks/app/transcript.py" --out "$W/run.json" say "I wait." "done"
  python3 -I "$REPO_ROOT/checks/app/vendor.py" "$W/run.json" --port-file "$W/run.vport" \
    --log "$W/run.vlog" --key-sha256 "$(printf '%s' "$key" | sha256sum | cut -d' ' -f1)" \
    --hold "0:$W/run.go" --redo-dropped 2>"$W/run.vendor.err" &
  VENDOR=$!
  wait_for 10 test -s "$W/run.vport" || fail "the fake vendor wrote no port: $(tail -c 400 "$W/run.vendor.err")"
  as_dev PUT /admin/providers/fake "$(jq -nc --arg u "http://127.0.0.1:$(cat "$W/run.vport")" --arg k "$key" \
    '{kind: "anthropic", model: "claude-opus-5-5", base_url: $u, roles: [], run_tokens: 2000000, key: $k}')" \
    -H 'If-None-Match: *'
  [[ $HTTP_STATUS == 201 ]] || fail "setting up the provider: $HTTP_STATUS $(head -c 400 "$RESP")"
  as_dev POST /runs '{"provider": "fake", "target": "dev-ssh", "task": "Wait"}'
  [[ $HTTP_STATUS == 201 ]] || fail "starting the run: $HTTP_STATUS $(head -c 400 "$RESP")"
  runner_up() { RUNNER=$(tree_role agent-run) && [[ -n $RUNNER && $RUNNER != *$'\n'* ]]; }
  wait_for 10 runner_up || fail "the run has no runner: $(tree_role agent-run | tr '\n' ' ')"
  # Its session is open once it has an adapter beside the terminal's and the agent's.
  wait_for 10 adapters_are 3 || fail "the run opened no session: $(adapters) adapters"
}

# The edge started in a dead one's place for the Nth time is ready, and is the only one.
restarted() { # N
  local ready
  ready=$(grep -c 'another edge is ready' "$SALSA_STATE/stderr" || true)
  ((ready >= $1)) && [[ $(tree_role edge | wc -l) == 1 ]]
}

jobs_env
with_sessions
with_run
mapfile -t AGENT < <(tree_role adapter | grep -vx "$T_PID")
((${#AGENT[@]} == 2)) || fail "want the agent's and the run's sessions' adapters beside the terminal's: ${AGENT[*]}"
kill -KILL "$E"
wait_for 5 restarted 1 || fail "no other edge was ready within 5 s of kill -9 of the edge"
alive "$SALSA_PID" || fail "salsa serve exited after kill -9 of the edge"
log_has 'the edge exited' || fail "the log has no line matching 'the edge exited'"
log_has 'adopted the sessions a dead edge kept' 'offered=3' 'adopted=3' ||
  fail "the new edge didn't adopt the terminal session, the agent's and the run's"
alive "$T_PID" || fail "the terminal session's adapter didn't outlive its edge"
alive "${AGENT[0]}" || fail "the agent session's adapter didn't outlive its edge"
alive "${AGENT[1]}" || fail "the run's session's adapter didn't outlive its edge"
alive "$RUNNER" || fail "the run's runner didn't outlive its edge"
log_has 'runner adopted' || fail "the new edge didn't adopt the run's runner"
[[ $(tree_role agent-run) == "$RUNNER" ]] || fail "another runner for the run: $(tree_role agent-run | tr '\n' ' ')"
# Five deaths are restarts; the sixth within 10 minutes stops salsa serve.
for i in 2 3 4 5; do
  kill -KILL "$(tree_role edge)"
  wait_for 5 restarted "$i" || fail "no other edge was ready within 5 s of the edge's death $i"
done
mapfile -t TREE < <(
  echo "$SALSA_PID"
  children "$SALSA_PID"
)
kill -KILL "$(tree_role edge)"
ends_failed "the sixth kill -9 of the edge" 'the edge died 5 times within'
alive "$RUNNER" && fail "the run's runner outlived salsa serve"

salsa_start --config "$W/salsa.toml"
serve_env
with_sessions
kill -KILL "$D"
ends_failed "kill -9 of the dialer" 'the dialer exited'

salsa_start --config "$W/salsa.toml"
serve_env
with_sessions
pid=$SALSA_PID
kill -KILL "$pid"
wait "$pid" 2>/dev/null || true
SALSA_PID=""
gone_within 2000 "${TREE[@]:1}" || fail "the edge, dialer or adapters outlived kill -9 of salsa serve: ${TREE[*]:1}"
echo ok
