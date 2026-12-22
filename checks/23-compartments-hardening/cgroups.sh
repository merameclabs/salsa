#!/usr/bin/env bash
# Gate 23: session classes. Each part prints `ok: PART`.
# 1. [cgroups]' refusals: salsa serve exits 1 with its message, each naming the class and the key,
#    before it starts anything.
# 2. Defaults: salsa serve alone in a delegated cgroup that has the cpu controller. A terminal
#    session's cgroup holds the terminal class's defaults and an agent session's the agent class's;
#    `adapter started` names each class.
# 3. Overrides: [cgroups.terminal] cpu_percent = 10 and pids_max = 12, [cgroups.agent]
#    memory_max_mib = 16.
#    - The terminal session's cgroup holds them. A flood in it is throttled (cpu.stat's
#      nr_throttled above 0), and the session answers afterwards.
#    - An agent session's adapter is OOM-killed by a 16 MiB fs_read (it holds the file and its
#      encoding at once): `adapter killed by the OOM killer` with its session, class and
#      memory_max, and its handle then answers session_expired.
set -euo pipefail
source "$REPO_ROOT/checks/23-compartments-hardening/lib.sh"
trap 'jobs_cleanup; remove_cgroup' EXIT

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
refused $'[cgroups.terminal]\nmemory_max_mib = 8' \
  '[cgroups.terminal] memory_max_mib is 8; it must be an integer from 16 to 65536'
refused $'[cgroups.agent]\nmemory_max_mib = 65537' \
  '[cgroups.agent] memory_max_mib is 65537; it must be an integer from 16 to 65536'
refused $'[cgroups.agent]\npids_max = 4097' \
  '[cgroups.agent] pids_max is 4097; it must be an integer from 8 to 4096'
refused $'[cgroups.terminal]\npids_max = 7' \
  '[cgroups.terminal] pids_max is 7; it must be an integer from 8 to 4096'
refused $'[cgroups.agent]\ncpu_percent = 4' \
  '[cgroups.agent] cpu_percent is 4; it must be an integer from 5 to 6400'
refused $'[cgroups.terminal]\ncpu_percent = "50"' \
  '[cgroups.terminal] cpu_percent is "50"; it must be an integer from 5 to 6400'
refused $'[cgroups.terminal]\nmemory_max = 64' \
  '[cgroups.terminal] has no key memory_max'
refused $'[cgroups.desktop]\npids_max = 32' \
  '[cgroups] has no class desktop: terminal, agent, full, lean, frame, encode or broker'
echo "ok: refusals"

# 2. Defaults, in a delegated cgroup with cpu.
make_cgroup cpu
sshd_start
TARGET_HOME=$SSHD_DIR/home
CFG=$W/salsa.toml
target_toml dev-ssh "$SSHD_PORT" "$SSHD_HOSTKEY" >"$CFG"
real=$SALSA_BIN
SALSA_BIN=$W/salsa-in-cgroup salsa_start --config "$CFG"
SALSA_BIN=$real
serve_env
log_has 'cgroups enabled' "$(regex_quote "$REL")" 'cpu="?true' ||
  fail "the log has no 'cgroups enabled' line naming $REL with cpu=true: $(grep -i cgroup "$SALSA_STATE/stderr" | head -n 5)"

val() { cat "$CG/$1/$2" 2>/dev/null || echo "(no $CG/$1/$2)"; }
want() { # SESSION FILE VALUE
  [[ $(val "$1" "$2") == "$3" ]] || fail "$1: $2 is '$(val "$1" "$2")', want '$3'"
}
class_files() { # SESSION MEMORY_MAX PIDS_MAX CPU_MAX
  want "$1" memory.max "$2"
  want "$1" pids.max "$3"
  want "$1" cpu.max "$4"
  want "$1" memory.oom.group 1
  if [[ -e $CG/$1/memory.swap.max ]]; then want "$1" memory.swap.max 0; fi
}
agent_session() { # sets H, A and A_SID: a new agent session and its adapter
  local before p
  before=" $(tree_role adapter | tr '\n' ' ') "
  api POST /sessions "{\"target\":\"dev-ssh\",\"open_key\":\"cg-$RANDOM\"}"
  expect 201
  H=$(jq -r .handle "$RESP")
  A=""
  for p in $(tree_role adapter); do
    if [[ $before != *" $p "* ]]; then A=$p; fi
  done
  [[ -n $A ]] || fail "the new agent session has no adapter"
  A_SID=$(session_of "$A")
}

hold_terminal T 20000
agent_session
class_files "$T_SID" 134217728 32 "20000 20000"
class_files "$A_SID" 268435456 32 "20000 20000"
log_has 'adapter started' "$(regex_quote "$T_SID")" 'class="?terminal"?( |$)' ||
  fail "no 'adapter started' line with class=terminal for $T_SID"
log_has 'adapter started' "$(regex_quote "$A_SID")" 'class="?agent"?( |$)' ||
  fail "no 'adapter started' line with class=agent for $A_SID"
api POST "/sessions/$H/jobs" '{"cmd":"echo class-ok"}'
expect 201
kill "$T_PROBE" 2>/dev/null || true
salsa_stop || fail "salsa serve didn't stop cleanly"
echo "ok: defaults"

# 3. Overrides: throttling, the task limit, and an OOM kill.
head -c 12000000 /dev/urandom | base64 >"$TARGET_HOME/flood.txt"
head -c 16777216 /dev/urandom >"$TARGET_HOME/big.bin"
{
  printf '[cgroups.terminal]\ncpu_percent = 10\npids_max = 12\n\n[cgroups.agent]\nmemory_max_mib = 16\n\n'
  target_toml dev-ssh "$SSHD_PORT" "$SSHD_HOSTKEY"
} >"$CFG"
# A fresh cgroup: part 2's supervisor enabled controllers in $CG's cgroup.subtree_control, so cgroup
# v2's no-internal-process rule would refuse the wrapper's move into $CG (EBUSY).
remove_cgroup
make_cgroup cpu
SALSA_BIN=$W/salsa-in-cgroup salsa_start --config "$CFG"
SALSA_BIN=$real
serve_env

dir=$(mktemp -d "$W/flood.XXXXXX")
cat >"$dir/script.jsonl" <<'SCRIPT'
{"wait_prompt": true}
{"type": "cat ~/flood.txt; echo FLOOD-\"\"END\r"}
{"wait": "FLOOD-END", "timeout_ms": 120000}
{"dev": "stats", "save": "flooded"}
{"type": "echo AFTER-\"\"THROTTLE\r"}
{"wait": "AFTER-THROTTLE", "timeout_ms": 10000}
{"dev": "stats", "save": "answered"}
{"sleep_ms": 3000}
SCRIPT
"$DEV" probe term --url "$SALSA_SWP" --insecure --target dev-ssh --script "$dir/script.jsonl" --out "$dir" \
  >"$dir/probe.out" 2>"$dir/probe.err" &
probe=$!
sid=""
for ((i = 0; i < 1000; i++)); do
  sid=$(jq -er .session_id "$dir/session.json" 2>/dev/null) && break
  sid=""
  sleep 0.01
done
[[ -n $sid ]] || fail "the flood's terminal session didn't open: $(tail -c 400 "$dir/probe.err")"
wait_for 5 test -d "$CG/$sid" || fail "the terminal session $sid has no cgroup in $CG"
class_files "$sid" 134217728 12 "2000 20000"
wait_for 150 test -s "$dir/flooded.json" || fail "the flood didn't finish within 150 s: $(tail -c 400 "$dir/probe.err")"
throttled=$(awk '$1 == "nr_throttled" { print $2 }' "$CG/$sid/cpu.stat")
[[ $throttled =~ ^[0-9]+$ ]] && ((throttled > 0)) ||
  fail "with cpu_percent = 10, the flood's cgroup has nr_throttled '$throttled', want above 0"
wait_for 15 test -s "$dir/answered.json" || fail "the throttled session didn't answer after its flood: $(tail -c 400 "$dir/probe.err")"
wait "$probe" || fail "the flood's probe failed: $(tail -c 400 "$dir/probe.err")"
echo "ok: throttled"

agent_session
class_files "$A_SID" 16777216 32 "20000 20000"
api POST "/sessions/$H/fs/read" "{\"path\":\"$TARGET_HOME/big.bin\"}"
[[ $HTTP_STATUS != 200 ]] || fail "a 16 MiB fs_read with [cgroups.agent] memory_max_mib = 16 answered 200; want its adapter OOM-killed"
oom_logged() {
  log_has 'adapter killed by the OOM killer' "$(regex_quote "$A_SID")" 'class="?agent"?( |$)' 'memory_max="?16777216"?( |$)'
}
wait_for 10 oom_logged ||
  fail "no 'adapter killed by the OOM killer' line with session $A_SID, class=agent and memory_max=16777216: $(grep -iE 'oom|adapter exited' "$SALSA_STATE/stderr" | tail -n 5)"
wait_for 10 test ! -d "$CG/$A_SID" || fail "$CG/$A_SID remained after its adapter was killed"
api POST "/sessions/$H/jobs" '{"cmd":"true"}'
expect 410 session_expired false
echo "ok: oom"
salsa_stop || fail "salsa serve didn't stop cleanly"
echo ok
