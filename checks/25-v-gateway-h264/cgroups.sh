#!/usr/bin/env bash
# Gate 25: the full class's cgroups. Each part prints `ok: PART`.
# 1. Refusals: [cgroups.full], [cgroups.frame] and [cgroups.encode] values out of range, each named;
#    and an unknown class's new message.
# 2. Defaults, with salsa serve alone in a delegated cgroup that has the cpu controller: a desktop
#    session's S, S.frame and S.encode hold the full, frame and encode defaults; `adapter started`
#    says class=full, and `display process started` names each display process; once the session
#    closes, all three directories are removed.
# 3. [cgroups.frame] memory_max_mib = 16 on a 4096x2160 desktop: salsa frame is OOM-killed, logged as
#    `display process killed by the OOM killer` with process=frame and memory_max=16777216; it is
#    restarted (`the session's display restarts`), killed again at the restart's repaint, and once
#    it has failed past the restarts' bound the session ends display_failed.
set -euo pipefail
source "$REPO_ROOT/checks/25-v-gateway-h264/lib.sh"
trap cleanup25 EXIT

# 1. Refusals.
refused() { # TOML MESSAGE
  local f=$W/refused.toml st rc=0
  printf '%s\n' "$1" >"$f"
  st=$(mktemp -d "$W/refused-state.XXXXXX")
  timeout 20 "$SALSA_BIN" serve --dev --listen 127.0.0.1:0 --state-dir "$st" --web-root "$REPO_ROOT/web/dist" \
    --config "$f" >"$W/refused.out" 2>"$W/refused.err" </dev/null || rc=$?
  ((rc == 1)) || fail "with $(tr '\n' ' ' <"$f"): salsa serve exited $rc, want 1. stderr: $(tail -c 400 "$W/refused.err")"
  grep -qxF "salsa serve: $2" "$W/refused.err" ||
    fail "with $(tr '\n' ' ' <"$f"): no line 'salsa serve: $2'. stderr: $(tail -c 600 "$W/refused.err")"
  [[ ! -s $W/refused.out ]] || fail "salsa serve printed a startup line before refusing: $(head -c 200 "$W/refused.out")"
}
refused $'[cgroups.full]\nmemory_max_mib = 8' \
  '[cgroups.full] memory_max_mib is 8; it must be an integer from 16 to 65536'
refused $'[cgroups.frame]\npids_max = 7' \
  '[cgroups.frame] pids_max is 7; it must be an integer from 8 to 4096'
refused $'[cgroups.encode]\ncpu_percent = 6401' \
  '[cgroups.encode] cpu_percent is 6401; it must be an integer from 5 to 6400'
refused $'[cgroups.encode]\nmemory = 64' \
  '[cgroups.encode] has no key memory'
refused $'[cgroups.video]\npids_max = 32' \
  '[cgroups] has no class video: terminal, agent, full, lean, frame, encode or broker'
echo "ok: refusals"

val() { cat "$CG/$1/$2" 2>/dev/null || echo "(no $CG/$1/$2)"; }
want() { # DIR FILE VALUE
  [[ $(val "$1" "$2") == "$3" ]] || fail "$1: $2 is '$(val "$1" "$2")', want '$3'"
}
class_files() { # DIR MEMORY_MAX PIDS_MAX CPU_MAX
  want "$1" memory.max "$2"
  want "$1" pids.max "$3"
  want "$1" cpu.max "$4"
  want "$1" memory.oom.group 1
  if [[ -e $CG/$1/memory.swap.max ]]; then want "$1" memory.swap.max 0; fi
}

# 2. Defaults.
vnc_start A
CFG=$W/salsa.toml
video_toml dev-vnc "$A_PORT" >"$CFG"
make_cgroup cpu
real=$SALSA_BIN
SALSA_BIN=$W/salsa-in-cgroup salsa_start --config "$CFG"
SALSA_BIN=$real
hold_desktop D dev-vnc 15000 --egress v
display_pids D
for d in "$D_SID" "$D_SID.frame" "$D_SID.encode"; do
  wait_for 5 test -d "$CG/$d" || fail "the desktop session has no cgroup $CG/$d"
done
class_files "$D_SID" 134217728 32 "20000 20000"
class_files "$D_SID.frame" 402653184 16 "20000 20000"
class_files "$D_SID.encode" 1073741824 16 "40000 20000"
grep -qx "$D_FRAME" "$CG/$D_SID.frame/cgroup.procs" || fail "salsa frame $D_FRAME isn't in $CG/$D_SID.frame"
grep -qx "$D_ENCODE" "$CG/$D_SID.encode/cgroup.procs" || fail "salsa encode $D_ENCODE isn't in $CG/$D_SID.encode"
grep -qx "$D_PID" "$CG/$D_SID/cgroup.procs" || fail "the adapter $D_PID isn't in $CG/$D_SID"
S=$(regex_quote "$D_SID")
log_has 'adapter started' "$S" 'class="?full"?( |$)' || fail "no 'adapter started' line for $D_SID with class=full"
for r in frame encode; do
  log_has 'display process started' "$S" "process=\"?$r\"?( |$)" ||
    fail "no 'display process started' line for $D_SID with process=$r"
done
probe_done D 30 || fail "the desktop probe didn't end its hold"
jq -e '.closed == "client_closed"' "$W/D.json" >/dev/null || fail "the desktop session: $(cat "$W/D.json")"
for d in "$D_SID" "$D_SID.frame" "$D_SID.encode"; do
  wait_for 5 test ! -d "$CG/$d" || fail "$CG/$d remained after the session ended"
done
salsa_stop || fail "salsa serve didn't stop cleanly"
echo "ok: defaults"

# 3. An OOM kill of salsa frame. A fresh cgroup: part 2's supervisor enabled controllers in $CG's
# cgroup.subtree_control, so cgroup v2's no-internal-process rule would refuse the wrapper's move
# into $CG (EBUSY), as in gate 23.
vnc_start B --size 4096x2160
{
  printf '[cgroups.frame]\nmemory_max_mib = 16\n\n'
  video_toml dev-vnc-big "$B_PORT"
} >"$CFG"
remove_cgroup
make_cgroup cpu
SALSA_BIN=$W/salsa-in-cgroup salsa_start --config "$CFG"
SALSA_BIN=$real
desktop oom dev-vnc-big --egress v --hold-ms 15000
[[ $RC == 0 ]] || fail "the OOM probe exited $RC: $(tail -c 400 "$W/oom.err")"
jq -e '.closed == "display_failed"' "$W/oom.json" >/dev/null ||
  fail "with [cgroups.frame] memory_max_mib = 16 on 4096x2160, the session: $(cat "$W/oom.json"), want display_failed"
SID=$(jq -r .session_id "$W/oom.json")
oom_logged() {
  log_has 'display process killed by the OOM killer' "$(regex_quote "$SID")" 'process="?frame"?( |$)' 'memory_max="?16777216"?( |$)'
}
wait_for 10 oom_logged ||
  fail "no 'display process killed by the OOM killer' line with session $SID, process=frame and memory_max=16777216: $(grep -iE 'oom|display process' "$SALSA_STATE/stderr" | tail -n 5)"
log_has "the session's display restarts" "$(regex_quote "$SID")" 'process="?frame"?( |$)' ||
  fail "no \"the session's display restarts\" line for $SID with process=frame"
log_has "the session's display failed" "$(regex_quote "$SID")" 'process="?frame"?( |$)' ||
  fail "no \"the session's display failed\" line for $SID with process=frame"
for d in "$SID" "$SID.frame" "$SID.encode"; do
  wait_for 10 test ! -d "$CG/$d" || fail "$CG/$d remained after the session ended"
done
salsa_stop || fail "salsa serve didn't stop cleanly"
echo "ok: oom"
echo ok
