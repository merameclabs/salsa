#!/usr/bin/env bash
# Gate 09: the adapter's sandbox as /proc shows it, for a terminal session's adapter and an
# agent session's: seccomp filters, no new privileges, no capabilities, not dumpable, no core
# dumps, a network namespace with only `lo`, and the `sandbox applied` log line. The agent
# session still runs jobs, so its target connection came from outside.
set -euo pipefail
source "$REPO_ROOT/checks/09-compartments/lib.sh"
trap jobs_cleanup EXIT

jobs_env
hold_terminal T 30000
api POST /sessions '{"target":"dev-ssh"}'
expect 201
H=$(jq -r .handle "$RESP")
api POST "/sessions/$H/jobs" '{"cmd":"echo sandboxed-ok"}'
expect 201
jq -e '.head | contains("sandboxed-ok")' "$RESP" >/dev/null || fail "the agent session's job: $(head -c 300 "$RESP")"

A=""
for p in $(tree_role adapter); do
  if [[ $p != "$T_PID" ]]; then A=$p; fi
done
[[ -n $A ]] || fail "the agent session has no adapter"
A_SID=$(session_of "$A")

check_adapter() { # PID SESSION WHAT
  local p=$1 sid=$2 what=$3 v c owner core ifs
  v=$(status_of "$p" Seccomp)
  [[ $v == 2 ]] || fail "$what: Seccomp is '$v', want 2 (filter mode)"
  v=$(status_of "$p" Seccomp_filters)
  if ! [[ $v =~ ^[0-9]+$ ]] || ((v < 2)); then fail "$what: Seccomp_filters is '$v', want at least 2"; fi
  v=$(status_of "$p" NoNewPrivs)
  [[ $v == 1 ]] || fail "$what: NoNewPrivs is '$v', want 1"
  for c in CapPrm CapEff CapBnd CapAmb; do
    v=$(status_of "$p" "$c")
    [[ $v == 0000000000000000 ]] || fail "$what: $c is '$v', want no capabilities"
  done
  owner=$(stat -c %u "/proc/$p/status")
  [[ $owner != "$(id -u)" ]] || fail "$what: /proc/$p/status is owned by uid $owner, so the adapter is dumpable"
  core=$(awk '/^Max core file size/ { print $5, $6 }' "/proc/$p/limits")
  [[ $core == "0 0" ]] || fail "$what: the core file size limit is '$core', want '0 0'"
  ifs=$(awk -F: 'NR > 2 { gsub(/ /, "", $1); print $1 }' "/proc/$p/net/dev" | paste -sd, -)
  [[ $ifs == lo ]] || fail "$what: its network namespace has the interfaces '$ifs', want only lo"
  log_has 'sandbox applied' "$sid" 'namespaces="?user,net' 'landlock="?full' 'seccomp="?on' ||
    fail "$what: no 'sandbox applied' line with namespaces=user,net, landlock=full and seccomp=on for $sid"
}
check_adapter "$T_PID" "$T_SID" "the terminal session's adapter"
check_adapter "$A" "$A_SID" "the agent session's adapter"

# Still working after all of that.
api POST "/sessions/$H/jobs" '{"cmd":"echo still-ok"}'
expect 201
jq -e '.head | contains("still-ok")' "$RESP" >/dev/null || fail "the agent session stopped working"
echo ok
