#!/usr/bin/env bash
# Gate 14: the keys process, black-box, on top of gate 09's process helpers.
# - With a terminal session and an agent session open, salsa serve has exactly one `salsa keys`
#   child, with --parent and --state-dir, leading its own process group, with no children.
# - It has no new privileges and no capabilities, and isn't dumpable (its /proc files aren't the
#   user's). Its `keys ready` line says landlock=full.
# - kill -9 of it: salsa serve logs `the keys process exited`, exits non-zero within 2 s, and the
#   whole tree goes. kill -9 of salsa serve takes the keys process within 2 s.
set -euo pipefail
source "$REPO_ROOT/checks/09-compartments/lib.sh"
trap jobs_cleanup EXIT

# shellcheck disable=SC2119  # jobs_env takes no TOML here
jobs_env
S=$SALSA_PID
hold_terminal T 20000
api POST /sessions '{"target":"dev-ssh"}'
expect 201
H=$(jq -r .handle "$RESP")
api POST "/sessions/$H/jobs" '{"cmd":"echo keys-agent-ok"}'
expect 201
jq -e '.status == "exited" and .exit_code == 0 and (.head | contains("keys-agent-ok"))' "$RESP" >/dev/null ||
  fail "the agent session's job: $(head -c 400 "$RESP")"

# role() knows keys (gate 09's lib).
mapfile -t keys < <(tree_role keys)
((${#keys[@]} == 1)) || fail "salsa serve has ${#keys[@]} keys children, want 1"
K=${keys[0]}
cmdline=" $(tr '\0' ' ' <"/proc/$K/cmdline") "
[[ $cmdline == *" keys "* && $cmdline == *" --parent $S "* && $cmdline == *" --state-dir $SALSA_STATE "* ]] ||
  fail "the keys process's arguments: $cmdline"
[[ $(stat_field "$K" 3) == "$K" ]] || fail "the keys process $K is in process group $(stat_field "$K" 3), not its own"
[[ -z $(children "$K") ]] || fail "the keys process has children: $(children "$K" | paste -sd' ')"
[[ $(status_of "$K" NoNewPrivs) == 1 ]] || fail "the keys process has NoNewPrivs $(status_of "$K" NoNewPrivs)"
[[ $(status_of "$K" CapEff) == 0000000000000000 ]] || fail "the keys process has CapEff $(status_of "$K" CapEff)"
owner=$(stat -c %u "/proc/$K/status")
[[ $owner != "$(id -u)" ]] || fail "/proc/$K/status is owned by uid $owner, so the keys process is dumpable"
log_has 'keys ready' 'landlock="?full"?( |$)' ||
  fail "no 'keys ready' line with landlock=full: $(grep 'keys ready' "$SALSA_STATE/stderr" || true)"

# kill -9 of the keys process ends everything.
mapfile -t TREE < <(
  echo "$S"
  children "$S"
)
kill -KILL "$K"
t0=$(mono_ms)
while alive "$S" && (($(mono_since "$t0") < 2000)); do sleep 0.01; done
alive "$S" && fail "salsa serve was still running 2 s after kill -9 of the keys process"
rc=0
wait "$S" || rc=$?
SALSA_PID=""
((rc != 0)) || fail "salsa serve exited 0 after kill -9 of the keys process; want a failure"
gone_within 1000 "${TREE[@]}" || fail "processes of the tree outlived the keys process: ${TREE[*]}"
log_has 'the keys process exited' || fail "the log has no 'the keys process exited' line"

# kill -9 of salsa serve takes the keys process with it.
salsa_start --config "$W/salsa.toml"
serve_env
mapfile -t keys < <(tree_role keys)
((${#keys[@]} == 1)) || fail "after a restart, salsa serve has ${#keys[@]} keys children, want 1"
pid=$SALSA_PID
kill -KILL "$pid"
wait "$pid" 2>/dev/null || true
SALSA_PID=""
gone_within 2000 "${keys[0]}" || fail "the keys process ${keys[0]} outlived kill -9 of salsa serve"
echo ok
