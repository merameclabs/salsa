#!/usr/bin/env bash
# Gate 49: the broker, black-box, with the software
# stand-in, in --dev, on a 1024x768 vnc testenv.
# - Before its startup line salsa serve logs `gpu broker ready backend=software device=0 … pid=P`;
#   it has one `salsa broker` child, `--parent` salsa serve and `--backend software`, leading its
#   own process group, sandboxed as the adapter is (/proc), with a `sandbox applied
#   process=broker` line (namespaces=user,net, landlock=full, seccomp=on).
# - `salsa-dev sandbox broker`: its digest is the live one; reading a file is EACCES, signalling
#   the edge EPERM, and connect, a TCP socket and exec are killed.
# - A person's desktop over V (salsa-dev probe desktop): a `salsa frame` and no `salsa encode`;
#   `display attached session=S process=broker pid=P device=0`; the dev stats' video.encode names
#   the broker (kind, backend, device, pid), color bt601-limited, broker.sessions 1; the probe got
#   V with color bt601-limited.
# - It closes: `display detached session=S process=broker reason=closed`, its `salsa frame` and
#   adapter reaped, the broker still running with the same pid.
# - A second desktop on the same testenv: the same broker; its native surface came off the free
#   list, so surfaces.zeroed is at least 1.
# - Started again in a delegated cgroup CG with the cpu controller: CG/broker holds the broker with
#   [cgroups.broker]'s defaults (memory.max 2147483648, pids.max 256, cpu.max `80000 20000`), and
#   is gone once salsa serve has stopped.
set -euo pipefail
source "$REPO_ROOT/checks/49-gpu-encode-broker/lib.sh"
trap cleanup49 EXIT

vnc_start A --size 1024x768
CFG=$W/salsa.toml
{
  printf '%s\n' "$SOFT"
  video_toml dev-vnc "$A_PORT"
} >"$CFG"
salsa_start --config "$CFG"
serve_env

# The broker, settled before the startup line.
B=$(broker_pid)
log_has 'gpu broker ready' 'backend="?software"?( |$)' 'device="?0"?( |$)' "pid=\"?$B\"?( |$)" ||
  fail "no 'gpu broker ready backend=software device=0 pid=$B' line: $(grep -i 'gpu broker' "$SALSA_STATE/stderr" | head -n 5)"
mapfile -t ARGV < <(argv_of "$B")
bargs=" ${ARGV[*]} "
[[ $bargs == *" --parent $SALSA_PID "* && $bargs == *" --backend software "* ]] ||
  fail "the broker's arguments are '$bargs', want --parent $SALSA_PID and --backend software"
[[ $(stat_field "$B" 3) == "$B" ]] || fail "the broker $B isn't the leader of its own process group"
sandboxed "$B" "the broker $B"
log_has 'sandbox applied' 'process="?broker"?( |$)' 'namespaces="?user,net' 'landlock="?full' 'seccomp="?on' ||
  fail "no 'sandbox applied process=broker' line with namespaces=user,net, landlock=full and seccomp=on"
echo "ok: one sandboxed salsa broker, ready before the startup line"

# Its profile, through the sandbox probe.
EDGE=$(tree_role edge)
[[ -n $EDGE ]] || fail "no edge child of salsa serve"
sb broker --describe
((SB_RC == 0)) || fail "salsa-dev sandbox broker --describe exited $SB_RC: $(tail -c 300 "$W/sb.err")"
want=$(jq -r .profile "$W/sb.json")
live=$(live_profile broker) || fail "no single profile digest on the live 'sandbox applied process=broker' lines"
[[ $want == "$live" ]] || fail "salsa-dev sandbox broker describes profile $want, but the live broker applied $live"
sb_errno broker EACCES read /etc/passwd
sb_errno broker EACCES read "$SALSA_STATE/salsa.db"
sb_errno broker EPERM signal "$EDGE"
sb_killed broker connect "127.0.0.1:$A_PORT"
sb_killed broker socket inet
sb_killed broker exec /bin/true
echo "ok: salsa-dev sandbox broker is the live profile, and its tripwires hold"

# A person's desktop over V, encoded by the broker.
hold_desktop D dev-vnc 15000 --egress v
S=$(regex_quote "$D_SID")
wait_for 5 log_has 'display attached' "$S" 'process="?broker"?( |$)' "pid=\"?$B\"?( |$)" 'device="?0"?( |$)' ||
  fail "no 'display attached session=$D_SID process=broker pid=$B device=0' line"
F=""
wait_for 5 display_of frame "$D_SID" >/dev/null || fail "desktop session $D_SID has no 'salsa frame'"
F=$(display_of frame "$D_SID")
! encode_of "$D_SID" || fail "desktop session $D_SID has a 'salsa encode' of its own"
attached() { stats_at d1 "$D_SID" && enc d1 '.frames > 0'; }
wait_for 10 attached || fail "the broker made no access unit for $D_SID: $(jq -c .video.encode "$W/d1.json" | head -c 600)"
enc d1 ".encoder.kind == \"broker\" and .encoder.backend == \"software\" and .encoder.device == 0
    and .pid == $B and .color == \"bt601-limited\" and .broker.sessions == 1
    and (.upload_us.n | type == \"number\")" ||
  fail "the session's encoder stats: $(jq -c .video.encode "$W/d1.json" | head -c 800)"
probe_done D 40 || fail "the desktop probe didn't end its 15 s hold"
jq -e '.closed == "client_closed" and .egress == "v" and .color == "bt601-limited" and .keyframes >= 1' "$W/D.json" >/dev/null ||
  fail "the desktop probe's outcome: $(head -c 600 "$W/D.json")"
echo "ok: a person's desktop is encoded by the broker, BT.601 at limited range, with no salsa encode"

# The session ends; the broker goes on.
gone_within 5000 "$D_PID" "$F" || fail "after the desktop session closed, its adapter or salsa frame was still running 5 s later"
wait_for 5 log_has 'display detached' "$S" 'process="?broker"?( |$)' 'reason="?closed' ||
  fail "no 'display detached session=$D_SID process=broker reason=closed' line"
alive "$B" || fail "the broker $B exited when a session closed"
[[ $(broker_pid) == "$B" ]] || fail "the broker's pid changed when a session closed"
echo "ok: a closed session detaches, and the broker goes on"

# A second desktop reuses the broker and the first's surface, zeroed.
hold_desktop E dev-vnc 8000 --egress v
second() { stats_at d2 "$E_SID" && enc d2 '.frames > 0'; }
wait_for 10 second || fail "the second desktop got no access unit: $(jq -c .video.encode "$W/d2.json" | head -c 600)"
enc d2 ".encoder.kind == \"broker\" and .pid == $B and .broker.sessions == 1 and .broker.surfaces.zeroed >= 1" ||
  fail "the second desktop's encoder stats (same broker, a surface zeroed off the free list): $(jq -c .video.encode "$W/d2.json" | head -c 800)"
probe_done E 30 || fail "the second desktop probe didn't end"
echo "ok: a second desktop on the same broker, its surface zeroed"

# Its cgroup: salsa serve alone in a delegated cgroup with the cpu controller, as in gate 25's
# cgroups.sh (gate 23's make_cgroup).
salsa_stop || fail "salsa serve didn't stop cleanly"
make_cgroup cpu
real=$SALSA_BIN
SALSA_BIN=$W/salsa-in-cgroup salsa_start --config "$CFG"
SALSA_BIN=$real
B=$(broker_pid)
[[ -d $CG/broker ]] || fail "the broker has no cgroup $CG/broker"
cgv() { cat "$CG/broker/$1" 2>/dev/null || echo "(no $CG/broker/$1)"; }
for fv in "memory.max=2147483648" "pids.max=256" "cpu.max=80000 20000"; do
  [[ $(cgv "${fv%%=*}") == "${fv#*=}" ]] || fail "$CG/broker: ${fv%%=*} is '$(cgv "${fv%%=*}")', want '${fv#*=}'"
done
grep -qx "$B" "$CG/broker/cgroup.procs" || fail "the broker $B isn't in $CG/broker"
salsa_stop || fail "salsa serve didn't stop cleanly"
[[ ! -d $CG/broker ]] || fail "$CG/broker remained after salsa serve stopped"
echo ok
