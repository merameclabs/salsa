#!/usr/bin/env bash
# Gate 09: cgroups. The check makes an empty delegated cgroup and starts salsa serve alone in
# it, as a systemd service with Delegate=yes would be. Then:
#   - the log says `cgroups enabled`;
#   - the supervisor, edge and dialer are in OWN/salsa;
#   - each adapter is in OWN/<its session>, with its limit files and its session class's values:
#     memory.max 134217728 for the terminal session and 268435456 for the agent session, pids.max
#     32 and cpu.max 20000 20000 for both (cpu.max only when the cpu controller is there);
#   - the directories go when the sessions end.
# Started normally, in the check's own shared cgroup, the log says `cgroups unavailable` and
# sessions still work.
set -euo pipefail
source "$REPO_ROOT/checks/09-compartments/lib.sh"
CG=""
remove_cg() {
  [[ -n $CG && -d $CG ]] || return 0
  local d
  for d in "$CG"/*/; do rmdir "$d" 2>/dev/null || true; done
  rmdir "$CG" 2>/dev/null || true
}
trap 'jobs_cleanup; remove_cg' EXIT

# A parent we may create children in, move this check's processes out of our own cgroup into,
# and that delegates memory and pids to its children.
own=$(awk -F: '$1 == "0" { print $3 }' /proc/self/cgroup)
[[ -n $own ]] || fail "no cgroup v2 entry in /proc/self/cgroup: $(cat /proc/self/cgroup)"
parent=""
cand=$(dirname "/sys/fs/cgroup$own")
while [[ $cand == /sys/fs/cgroup/* ]]; do
  if [[ -w $cand && -w $cand/cgroup.procs ]] &&
    grep -qw memory "$cand/cgroup.subtree_control" && grep -qw pids "$cand/cgroup.subtree_control"; then
    parent=$cand
    break
  fi
  cand=$(dirname "$cand")
done
[[ -n $parent ]] || fail "no writable cgroup above /sys/fs/cgroup$own delegates memory and pids; run the gate from a shell under user@$(id -u).service"
CG=$parent/salsa-gate-$$-$RANDOM
mkdir "$CG"
REL=${CG#/sys/fs/cgroup}

sshd_start
# shellcheck disable=SC2034  # gate 05's jobs_cleanup (target_kill) reads it
TARGET_HOME=$SSHD_DIR/home
target_toml dev-ssh "$SSHD_PORT" "$SSHD_HOSTKEY" >"$W/salsa.toml"

# salsa serve, started alone in $CG: the wrapper moves itself there, then becomes salsa serve.
real=$SALSA_BIN
printf '#!/bin/sh\necho $$ >"%s/cgroup.procs" || exit 97\nexec "%s" "$@"\n' "$CG" "$real" >"$W/salsa-in-cgroup"
chmod +x "$W/salsa-in-cgroup"
SALSA_BIN=$W/salsa-in-cgroup salsa_start --config "$W/salsa.toml"
serve_env
log_has 'cgroups enabled' "$(regex_quote "$REL")" || fail "the log has no 'cgroups enabled' line naming $REL: $(grep -i cgroup "$SALSA_STATE/stderr" | head -n 5)"
if ! grep -qw memory "$CG/cgroup.subtree_control" || ! grep -qw pids "$CG/cgroup.subtree_control"; then
  fail "$CG/cgroup.subtree_control is '$(cat "$CG/cgroup.subtree_control")'; want memory and pids"
fi
cpu=false
if grep -qw cpu "$CG/cgroup.controllers"; then cpu=true; fi

EDGE_PID=$(tree_role edge)
DIALER_PID=$(tree_role dialer)
[[ -n $EDGE_PID && -n $DIALER_PID ]] || fail "salsa serve's tree has no edge ('$EDGE_PID') or no dialer ('$DIALER_PID')"
for p in "$SALSA_PID" $EDGE_PID $DIALER_PID; do
  [[ $(cat "/proc/$p/cgroup") == "0::$REL/salsa" ]] || fail "$(role "$p") $p is in $(cat "/proc/$p/cgroup"), not $REL/salsa"
done

hold_terminal T 6000
api POST /sessions '{"target":"dev-ssh"}'
expect 201
H=$(jq -r .handle "$RESP")
A=""
for p in $(tree_role adapter); do
  if [[ $p != "$T_PID" ]]; then A=$p; fi
done
[[ -n $A ]] || fail "the agent session has no adapter"
A_SID=$(session_of "$A")

value() { cat "$CG/$1/$2"; }
for triple in "$T_PID:$T_SID:134217728" "$A:$A_SID:268435456"; do
  IFS=: read -r p sid memory_max <<<"$triple"
  [[ $(cat "/proc/$p/cgroup") == "0::$REL/$sid" ]] || fail "adapter $p is in $(cat "/proc/$p/cgroup"), not $REL/$sid"
  [[ $(value "$sid" memory.max) == "$memory_max" ]] || fail "$sid: memory.max is $(value "$sid" memory.max), want $memory_max"
  [[ $(value "$sid" pids.max) == 32 ]] || fail "$sid: pids.max is $(value "$sid" pids.max), want 32"
  [[ $(value "$sid" memory.oom.group) == 1 ]] || fail "$sid: memory.oom.group is $(value "$sid" memory.oom.group)"
  if [[ -e $CG/$sid/memory.swap.max ]]; then
    [[ $(value "$sid" memory.swap.max) == 0 ]] || fail "$sid: memory.swap.max is $(value "$sid" memory.swap.max)"
  fi
  if $cpu; then
    [[ $(value "$sid" cpu.max) == "20000 20000" ]] || fail "$sid: cpu.max is $(value "$sid" cpu.max)"
  elif [[ -e $CG/$sid/cpu.max ]]; then
    fail "$sid has a cpu.max, but the cpu controller isn't delegated here"
  fi
done
api POST "/sessions/$H/jobs" '{"cmd":"echo in-cgroup"}'
expect 201

# The session cgroups go once their adapters end: the terminal's after its 6 s hold, the agent's
# on DELETE.
api DELETE "/sessions/$H"
expect 204
gone() { [[ ! -d $CG/$1 ]]; }
wait_for 15 gone "$T_SID" || fail "$CG/$T_SID remained after its session ended"
wait_for 5 gone "$A_SID" || fail "$CG/$A_SID remained after its session ended"
salsa_stop || fail "salsa serve didn't stop cleanly"
SALSA_BIN=$real

# Started in the check's own, shared cgroup: unavailable, and sessions work.
salsa_start --config "$W/salsa.toml"
serve_env
log_has 'cgroups unavailable' || fail "started in a shared cgroup, the log has no 'cgroups unavailable' line"
hold_terminal U 2000
[[ $(cat "/proc/$U_PID/cgroup") == "$(cat "/proc/$SALSA_PID/cgroup")" ]] ||
  fail "without cgroups the adapter is in $(cat "/proc/$U_PID/cgroup"), not salsa serve's cgroup"
echo ok
