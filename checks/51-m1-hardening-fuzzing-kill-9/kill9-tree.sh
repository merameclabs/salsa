#!/usr/bin/env bash
# Gate 51: kill -9 of salsa serve's tree, and the clean start after it. Four cases, each in a
# delegated cgroup with cpu (gate 23's make_cgroup), on a fresh state directory and one port, which
# the restart reuses, with the test sshd, two 1024x768 vnc testenvs and gate 49's stand-in [gpu]
# (sessions = 1). Before the kill each has:
# (a) a terminal session that closed; (b) a terminal session open after some output; (c) a desktop
# session open on the broker; (d) a detached job J1 (`salsa exec --yield-ms 500` exits 75); (e) a
# job J2 in its yield (`--yield-ms 60000`, in the background), found by its marker in the test
# sshd's spool.
#   supervisor  SIGKILL to salsa serve: every process of the tree gone within 2 s
#   keys        to `salsa keys`: `the keys process exited`; serve exits non-zero within 2 s; the
#               tree gone within 1 s more
#   edge        to `salsa edge` (edge-restart survival): `the edge exited`; salsa serve lives on,
#               and another edge is ready within 5 s, which adopts (b), the person's terminal,
#               (c), the person's desktop (its display started again, on the broker), and the
#               CLI's agent session that (d) and (e) ran on (their adapters live on), closes
#               the rest `unclean_shutdown` (their adapters gone within 2 s), among them (f), an
#               agent's desktop on dev-vnc2 opened just before the kill; then salsa serve is
#               stopped with SIGTERM, cleanly, (b), (c) and the agent session closing `shutdown`.
#               An agent run's runner would be adopted too, the same process going on (no run
#               is started here: gate 09's compartments.crash checks it), and goes with the tree
#               in the other cases, as an adapter does
#   dialer      to `salsa dialer`: `the dialer exited`; the same
# Then serve starts again (same state, --listen and cgroup) and the start is clean:
# 1. `listening` within 10 s, and no pid of the old tree alive;
# 2. no spool/.*.rec.tmp; no directory under the cgroup named for an old session; `gpu broker ready`;
# 3. `salsa audit verify` exits 0; each old session.opened has exactly one session.closed: (a) its
#    own reason; (b), (c) and the agent sessions unclean_shutdown (supervisor), the same but (b)
#    and the agent sessions shutdown (edge), or shutdown or unclean_shutdown (keys, dialer);
#    the same but (b), (c) and the agent sessions shutdown (edge);
# 4. within 15 s `salsa anchor verify` exits 0, and each old recording verifies ok with every
#    segment anchored, (a) complete, (b) and (c) incomplete in the supervisor case, and complete
#    in the edge case;
# 5. salsa.db passes PRAGMA integrity_check;
# 6. `salsa job dev-ssh:J1` prints tick 20 and exits 7; `salsa job dev-ssh:J2` prints late and
#    exits 3;
# 7. a new terminal echoes, a new desktop gets its first V frame on the broker, and `salsa exec
#    dev-ssh -- true` exits 0.
set -euo pipefail
# shellcheck source=lib.sh
source "$REPO_ROOT/checks/51-m1-hardening-fuzzing-kill-9/lib.sh"
REAL_BIN=$SALSA_BIN
BG_EXECS=()
cleanup_tree() {
  local p
  for p in "${BG_EXECS[@]}"; do kill "$p" 2>/dev/null || true; done
  cleanup51 # gate 25's part removes the cgroup
}
trap cleanup_tree EXIT

vnc_start A --size 1024x768
vnc_start Z --size 1024x768
sshd_start
TARGET_HOME=$SSHD_DIR/home
SPOOL=$TARGET_HOME/.salsa/jobs
CFG=$W/salsa.toml
{
  k9_toml
  printf '\n'
  target_toml dev-ssh "$SSHD_PORT" "$SSHD_HOSTKEY"
} >"$CFG"

# salsa serve inside $CG: on a fresh state directory and a free port, or (SALSA_KEEP_STATE=1 and
# SALSA_LISTEN) the same again. A start again goes into the same cgroup as a service manager that
# doesn't trim it would put it there: the killed run left its controllers enabled for the cgroup's
# children (so the kernel lets no process join it) and its children's directories, so it turns
# the controllers off for the children first. The directories stay, for the supervisor's sweep.
serve_in_cgroup() {
  local wrapper=$W/salsa-in-cgroup
  if [[ ${SALSA_KEEP_STATE:-} == 1 ]]; then
    wrapper=$W/salsa-in-cgroup-again
    {
      printf '#!/bin/sh
'
      printf 'for c in cpu memory pids; do echo "-$c" >"%s/cgroup.subtree_control" 2>/dev/null; done
' "$CG"
      printf 'echo $$ >"%s/cgroup.procs" || exit 97
exec "%s" "$@"
' "$CG" "$REAL_BIN"
    } >"$wrapper"
    chmod +x "$wrapper"
  fi
  SALSA_BIN=$wrapper salsa_start --config "$CFG"
  serve_env
}

# Every descendant of PID, one per line.
descendants() { # PID
  local c
  for c in $(children "$1"); do
    echo "$c"
    descendants "$c"
  done
}

# The job a CLI run named, as TARGET:JOB, from its stderr.
job_ref() { # NAME
  grep -o 'salsa job dev-ssh:j-[0-9a-f]\{24\}' "$W/$1.err" | head -n 1 | cut -d' ' -f3
}

# The job whose spool's output holds MARKER, as dev-ssh:JOB.
job_by_marker() { # MARKER
  local out
  out=$(grep -l -F -- "$1" "$SPOOL"/j-*/out 2>/dev/null | head -n 1) || return 1
  [[ -n $out ]] || return 1
  echo "dev-ssh:$(basename "$(dirname "$out")")"
}

old_sessions() { # FILE: the session.opened subjects of the old run, from the audit log
  jq -r '.entries[] | select(.action == "session.opened") | .subject' "$1"
}

opened_kind() { # FILE SID: the kind its session.opened says (terminal, agent, desktop)
  jq -r --arg s "$2" '.entries[] | select(.subject == $s and .action == "session.opened") | .detail.kind' "$1"
}

opened_target() { # FILE SID: the target its session.opened names
  jq -r --arg s "$2" '.entries[] | select(.subject == $s and .action == "session.opened") | .detail.target' "$1"
}

case_run() { # CASE
  local case=$1 role port t0 rc ms j1 j2 a_sid oldtree=() sids=() sid reason state left
  make_cgroup cpu
  # The probes' files of the case before: hold_desktop reads its session file as soon as it exists.
  rm -f "$W/C.session" "$W/C.json" "$W/N.session" "$W/N.json"
  unset SALSA_LISTEN
  SALSA_KEEP_STATE=0
  serve_in_cgroup
  port=${SALSA_URL##*:}
  wait_for 10 broker_ready || fail "$case: no 'gpu broker ready' line"

  # (a) A terminal that closed; (b) one open after some output; (c) a desktop on the broker.
  term_echo "$case-a"
  a_sid=$TERM_ECHO_SID
  term_bg B '{"wait_prompt": true, "timeout_ms": 15000}' "{\"type\": \"seq 1 5; echo K9''OUT-b\\r\"}" \
    '{"wait": "K9OUT-b", "timeout_ms": 15000}' '{"sleep_ms": 600000}'
  hold_desktop C dev-vnc 600000 --egress v
  wait_for 5 log_has 'display attached' "$(regex_quote "$C_SID")" 'process="?broker"?( |$)' ||
    fail "$case: the desktop $C_SID wasn't attached to the broker"
  # (d) A detached job; (e) one in its yield.
  cli "$case-d" exec --yield-ms 500 dev-ssh -- \
    "echo MARK-A-$K9_TOKEN-$case; for i in \$(seq 1 20); do echo tick \$i; sleep 0.5; done; exit 7"
  want_rc "$case-d" 75
  j1=$(job_ref "$case-d")
  [[ -n $j1 ]] || fail "$case: salsa exec named no job: $(cat "$W/$case-d.err")"
  "$REAL_BIN" exec --yield-ms 60000 dev-ssh -- "echo MARK-B-$K9_TOKEN-$case; sleep 6; echo late; exit 3" \
    >"$W/$case-e.out" 2>"$W/$case-e.err" </dev/null &
  BG_EXECS+=("$!")
  wait_for 10 job_by_marker "MARK-B-$K9_TOKEN-$case" >/dev/null ||
    fail "$case: no job in the test sshd's spool printed MARK-B-$K9_TOKEN-$case"
  j2=$(job_by_marker "MARK-B-$K9_TOKEN-$case")
  mapfile -t oldtree < <(descendants "$SALSA_PID")
  ((${#oldtree[@]} >= 7)) || fail "$case: salsa serve's tree has ${#oldtree[@]} processes: ${oldtree[*]}"

  # The kill.
  local serve=$SALSA_PID
  t0=$(stamp)
  if [[ $case == supervisor ]]; then
    kill -KILL "$serve"
    wait "$serve" 2>/dev/null || true
    SALSA_PID=""
    gone_within 2000 "${oldtree[@]}" ||
      fail "supervisor: processes of the tree outlived kill -9 of salsa serve by 2 s"
  elif [[ $case == edge ]]; then
    local victim b_pid c_pid agent_pids c_pids
    victim=$(tree_role edge)
    [[ -n $victim ]] || fail "edge: salsa serve has no edge child"
    b_pid=$(adapter_of "$B_SID") || fail "edge: (b) $B_SID has no adapter"
    c_pid=$(adapter_of "$C_SID") || fail "edge: (c) $C_SID has no adapter"
    mapfile -t agent_pids < <(descendants "$serve" | while read -r p; do
      [[ $p != "$b_pid" && $p != "$c_pid" && $(role "$p") == adapter ]] && echo "$p"
    done)
    ((${#agent_pids[@]} == 1)) ||
      fail "edge: want one agent session's adapter (the CLI's) beside (b)'s and (c)'s: ${agent_pids[*]}"
    # (f) An agent's desktop: not kept, it goes with the edge.
    api POST /sessions '{"target":"dev-vnc2"}'
    expect 201
    mapfile -t c_pids < <(descendants "$serve" | while read -r p; do
      [[ $p != "$b_pid" && $p != "$c_pid" && $p != "${agent_pids[0]}" && $(role "$p") == adapter ]] && echo "$p"
    done)
    ((${#c_pids[@]} == 1)) || fail "edge: want (f)'s adapter alone beside the kept ones: ${c_pids[*]}"
    kill -KILL "$victim"
    wait_for 5 log_has 'another edge is ready' || fail "edge: no other edge was ready within 5 s"
    alive "$serve" || fail "edge: salsa serve exited after kill -9 of the edge"
    log_has 'the edge exited' || fail "edge: no 'the edge exited' line"
    log_has 'adopted the sessions a dead edge kept' 'adopted=3' ||
      fail "edge: the new edge didn't adopt (b), (c) and the CLI's agent session, and them alone"
    alive "$b_pid" || fail "edge: (b)'s adapter didn't outlive its edge"
    alive "$c_pid" || fail "edge: (c)'s adapter didn't outlive its edge"
    alive "${agent_pids[0]}" || fail "edge: the CLI's agent session's adapter didn't outlive its edge"
    gone_within 2000 "${c_pids[@]}" || fail "edge: adapters of sessions not kept outlived their edge"
    attached_again() {
      (($(grep 'display attached' "$SALSA_STATE/stderr" | grep -F "$C_SID" | grep -c 'process="\?broker') >= 2))
    }
    wait_for 5 attached_again || fail "edge: (c)'s display wasn't attached to the broker again"
    log_has 'audit: closed [0-9]+ sessions an unclean shutdown left open' ||
      fail "edge: the new edge closed no session an unclean shutdown left open"
    salsa_stop || fail "edge: salsa serve didn't stop cleanly after the restart"
    gone_within 1000 "${oldtree[@]}" || fail "edge: processes of the tree outlived salsa serve by 1 s"
  else
    role=$case
    local victim
    victim=$(tree_role "$role")
    [[ -n $victim ]] || fail "$case: salsa serve has no $role child"
    kill -KILL "$victim"
    while alive "$serve" && (($(ms_since "$t0") < 2000)); do sleep 0.01; done
    alive "$serve" && fail "$case: salsa serve was still running 2 s after kill -9 of the $role"
    rc=0
    wait "$serve" || rc=$?
    SALSA_PID=""
    ((rc != 0)) || fail "$case: salsa serve exited 0 after kill -9 of the $role"
    gone_within 1000 "${oldtree[@]}" || fail "$case: processes of the tree outlived salsa serve by 1 s"
    local what=$role
    [[ $role == keys ]] && what="keys process"
    log_has "the $what exited" || fail "$case: no 'the $what exited' line"
  fi
  ms=$(ms_since "$t0")
  echo "$case: the tree was gone ${ms} ms after the kill"
  cp "$SALSA_STATE/stderr" "$W/$case-old.stderr"

  # The start after it: same state, --listen and cgroup.
  SALSA_KEEP_STATE=1
  SALSA_LISTEN=127.0.0.1:$port
  serve_in_cgroup
  for p in "${oldtree[@]}"; do
    ! alive "$p" || fail "$case: the old tree's $p is alive after the restart"
  done
  # 2. Leftovers.
  left=$(find "$SALSA_STATE/spool" -maxdepth 1 -name '.*.rec.tmp' | head -n 3)
  [[ -z $left ]] || fail "$case: the spool has temporary files after the restart: $left"
  wait_for 10 broker_ready || fail "$case: the new start logged no 'gpu broker ready'"
  # 3. The audit log.
  "$REAL_BIN" audit verify --state-dir "$SALSA_STATE" >"$W/$case-audit-verify.out" 2>&1 ||
    fail "$case: salsa audit verify: $(cat "$W/$case-audit-verify.out")"
  audit_entries "$W/$case-audit.json"
  mapfile -t sids < <(old_sessions "$W/$case-audit.json")
  ((${#sids[@]} >= 4)) || fail "$case: the old run opened ${#sids[@]} sessions: ${sids[*]}"
  for sid in "${sids[@]}"; do
    [[ ! -d $CG/$sid && ! -d $CG/$sid.frame && ! -d $CG/$sid.encode ]] ||
      fail "$case: the cgroup still has a directory for the old session $sid"
    [[ $(closes_of "$W/$case-audit.json" "$sid") == 1 ]] ||
      fail "$case: session $sid has $(closes_of "$W/$case-audit.json" "$sid") session.closed entries, want 1"
    reason=$(jq -r --arg s "$sid" '.entries[] | select(.subject == $s and .action == "session.closed") | .detail.reason' \
      "$W/$case-audit.json")
    if [[ $sid == "$a_sid" ]]; then
      [[ $reason != unclean_shutdown && $reason != shutdown ]] || fail "$case: (a) $sid closed $reason"
    elif [[ $case == edge && ($sid == "$B_SID" || $sid == "$C_SID") ]]; then
      [[ $reason == shutdown ]] || fail "edge: $sid, adopted, closed $reason, want shutdown"
    elif [[ $case == edge && $(opened_target "$W/$case-audit.json" "$sid") == dev-vnc2 ]]; then
      [[ $reason == unclean_shutdown ]] || fail "edge: (f) $sid, an agent's desktop, closed $reason, want unclean_shutdown"
    elif [[ $case == edge && $(opened_kind "$W/$case-audit.json" "$sid") == agent ]]; then
      [[ $reason == shutdown ]] || fail "edge: the agent session $sid, adopted, closed $reason, want shutdown"
    elif [[ $case == supervisor || $case == edge ]]; then
      [[ $reason == unclean_shutdown ]] || fail "$case: session $sid closed $reason, want unclean_shutdown"
    else
      [[ $reason == shutdown || $reason == unclean_shutdown ]] ||
        fail "$case: session $sid closed $reason, want shutdown or unclean_shutdown"
    fi
  done
  # The edge case's were closed by the edge started in the dead one's place.
  if [[ $case == supervisor ]]; then
    log_has 'audit: closed [0-9]+ sessions an unclean shutdown left open' ||
      fail "$case: no 'audit: closed N sessions an unclean shutdown left open' line"
  fi
  # 4. Anchors and recordings.
  anchored_all() {
    "$REAL_BIN" anchor verify --state-dir "$SALSA_STATE" >"$W/$case-anchor.out" 2>&1 || return 1
    local s
    for s in "${sids[@]}"; do
      [[ -f $SALSA_STATE/spool/$s.rec ]] || continue
      "$REAL_BIN" recording verify "$s" --json --state-dir "$SALSA_STATE" >"$W/$case-rec-$s.json" 2>/dev/null ||
        return 1
      jq -e '.ok == true and .anchored_segments == .segments' "$W/$case-rec-$s.json" >/dev/null || return 1
    done
  }
  wait_for 15 anchored_all ||
    fail "$case: 15 s after the start, anchor verify or a recording isn't whole: $(cat "$W/$case-anchor.out"; for s in "${sids[@]}"; do head -c 300 "$W/$case-rec-$s.json" 2>/dev/null; done)"
  for s in "$a_sid" "$B_SID" "$C_SID"; do
    [[ -f $W/$case-rec-$s.json ]] || fail "$case: session $s has no recording"
  done
  jq -e '.state == "complete"' "$W/$case-rec-$a_sid.json" >/dev/null ||
    fail "$case: (a)'s recording: $(cat "$W/$case-rec-$a_sid.json")"
  # (b) and (c) were open when their adapters died. With the supervisor killed they die at once
  # (PR_SET_PDEATHSIG), and their recordings end torn: incomplete. With the edge killed, both live
  # on and end at the clean stop: complete.
  for s in "$B_SID" "$C_SID"; do
    state=$(jq -r .state "$W/$case-rec-$s.json")
    case $case in
      supervisor) [[ $state == incomplete ]] ;;
      edge) [[ $state == complete ]] ;;
      *) true ;;
    esac || fail "$case: $s's recording: $(cat "$W/$case-rec-$s.json"), want incomplete"
    echo "$case: $s's recording verifies ok, $state, every segment anchored"
  done
  # 5. The store.
  python3 -I -c 'import sqlite3, sys; c = sqlite3.connect(f"file:{sys.argv[1]}?mode=ro", uri=True); r = c.execute("PRAGMA integrity_check").fetchone()[0]; sys.exit(0 if r == "ok" else f"integrity_check: {r}")' \
    "$SALSA_STATE/salsa.db" || fail "$case: salsa.db's integrity check failed"
  # 6. The jobs.
  cli "$case-j1" job "$j1" --yield-ms 20000
  want_rc "$case-j1" 7
  grep -qx 'tick 20' "$W/$case-j1.out" || fail "$case: J1's output: $(tail -c 300 "$W/$case-j1.out")"
  cli "$case-j2" job "$j2" --yield-ms 20000
  want_rc "$case-j2" 3
  grep -qx 'late' "$W/$case-j2.out" || fail "$case: J2's output: $(tail -c 300 "$W/$case-j2.out")"
  # 7. New sessions.
  term_echo "$case-new"
  hold_desktop N dev-vnc 3000 --egress v
  wait_for 5 log_has 'display attached' "$(regex_quote "$N_SID")" 'process="?broker"?( |$)' ||
    fail "$case: the new desktop $N_SID wasn't attached to the broker"
  probe_done N 30 || fail "$case: the new desktop's probe didn't end"
  jq -e '.egress == "v" and .keyframes >= 1' "$W/N.json" >/dev/null ||
    fail "$case: the new desktop got no V frame: $(head -c 400 "$W/N.json")"
  cli "$case-x" exec dev-ssh -- true
  want_rc "$case-x" 0
  salsa_stop || fail "$case: salsa serve didn't stop cleanly after the restart"
  remove_cgroup
  echo "ok: $case: ${#sids[@]} old sessions closed once each; recordings anchored; J1 and J2 read to their ends; new sessions work"
}

for c in supervisor keys edge dialer; do
  case_run "$c"
done
