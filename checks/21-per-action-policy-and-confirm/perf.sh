#!/usr/bin/env bash
# Gate 21's bench, on a release salsa serve in login mode with the test IdP and sshd. A policy of 22
# rules is set (the built-in's 5, 15 forbids by command pattern, a hold by path and a forbid by
# tag), and alice mints a connector token for every tool on dev-ssh and prod-ssh (tagged prod).
# Then:
# - policy_run_ms: 50 MCP shell_run calls of `true` on dev-ssh, each allowed, decided and audited,
#   each with a call_id of its own, on one kept-alive HTTPS connection, after 5 to warm up
#   (mcp21.py bench-run);
# - confirm_resume_ms: 20 held shell_runs of `true` on prod-ssh; each one's retry waits with its
#   requestState while alice confirms through the page's API; the time from that answer to the
#   retry's result (mcp21.py bench-confirm).
# It prints one JSON object: {"policy_run_ms": {"p50", "p95", "max", "n"}, "confirm_resume_ms": {…}}.
# POLICYPERF_WARM, POLICYPERF_RUNS and POLICYPERF_CONFIRMS change the counts: the gate's bench.paths
# runs the same steps with a few of each before a merge, untimed (a measure runs on main alone), so
# that a change to what the bench reads (the held call's link) is told before it merges.
set -euo pipefail
WARM=${POLICYPERF_WARM:-5} RUNS=${POLICYPERF_RUNS:-50} CONFIRMS=${POLICYPERF_CONFIRMS:-20}
source "$REPO_ROOT/checks/21-per-action-policy-and-confirm/lib.sh"
trap cleanup19 EXIT

STATE=$W/login
conn_env
tagged prod-ssh ops prod
rules=()
for i in $(seq 1 15); do
  rules+=("@id(\"no-bad-$i\") forbid (principal, action in [Salsa::Action::\"shell.run\", Salsa::Action::\"secret.sudo\"], resource) when { context.command like \"*bad-$i*\" };")
done
rules+=('@id("hold-etc") @hold("confirm") permit (principal, action == Salsa::Action::"file.write", resource) when { context.path like "/etc/*" };')
rules+=('@id("no-pci") forbid (principal, action, resource) when { resource.tags.contains("pci") };')
policy_file perf "${rules[@]}"
policy_set perf
tcli pshow policy show --json
jq -e '.policies | length == 22' "$W/pshow.out" >/dev/null || fail "the bench's policy hasn't 22 rules: $(head -c 300 "$W/pshow.out")"
mint perf "$ALICE" perf shell_run,shell_write,fs_read,fs_write,wait_event dev-ssh,prod-ssh
T=$CT
mj od call --token "$T" session_open '{"target":"dev-ssh","open_key":"perf-d"}'
complete od
HD=$(jqr od .sc.handle)
mj op call --token "$T" session_open '{"target":"prod-ssh","open_key":"perf-p"}'
complete op
HP=$(jqr op .sc.handle)
m21 bench-run --token "$T" --handle "$HD" --count "$WARM" >"$W/warm.json" 2>"$W/warm.err" ||
  fail "the run warm-up failed: $(tail -c 400 "$W/warm.err")"
m21 bench-run --token "$T" --handle "$HD" --count "$RUNS" >"$W/run.json" 2>"$W/run.err" ||
  fail "bench-run failed: $(tail -c 400 "$W/run.err")"
m21 bench-confirm --token "$T" --cookie "$ALICE" --handle "$HP" --count "$CONFIRMS" >"$W/confirm.json" 2>"$W/confirm.err" ||
  fail "bench-confirm failed: $(tail -c 400 "$W/confirm.err")"
jq -e --argjson r "$RUNS" '.policy_run_ms.n == $r' "$W/run.json" >/dev/null ||
  fail "bench-run timed other than $RUNS calls: $(head -c 300 "$W/run.json")"
jq -e --argjson c "$CONFIRMS" '.confirm_resume_ms.n == $c' "$W/confirm.json" >/dev/null ||
  fail "bench-confirm timed other than $CONFIRMS confirmations: $(head -c 300 "$W/confirm.json")"
jq -cs '{policy_run_ms: .[0].policy_run_ms, confirm_resume_ms: .[1].confirm_resume_ms}' "$W/run.json" "$W/confirm.json"
