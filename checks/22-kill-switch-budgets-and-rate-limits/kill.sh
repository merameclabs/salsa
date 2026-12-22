#!/usr/bin/env bash
# Gate 22: a kill from the page, black-box, in login mode with the test IdP and sshd. Alice's
# connector token "killme" has, before the kill:
# - on dev-ssh, one session with a plain job, a tty job, a job that ignores TERM, a job started with
#   yield_ms 0 just before the kill, and a job whose shell_run (in a lane of its own) still waits when
#   the kill lands (the edge records its job before the adapter starts it);
# - on lab-ssh, a detached job (its session closed), so a kill session must stop it;
# - on q-ssh (max_sessions 2: one job slot), a running job and a queued one;
# - on prod-ssh (tagged prod), a held call's pending approval;
# - a call in flight (wait_event), besides that shell_run.
# Alice kills it from the page (agent_kill; her connector tokens through connector_token_list, the
# lift through agent_lift). Within 2 s the answer comes, with its outcome; every job's processes are
# gone; its sessions end `killed` and their adapters exit; the queued job never runs; the approval
# is expired; the call in flight and every later call are agent_killed. Alice's other token and
# bob's keep their jobs. The audit has agent.killed and, after the lift, agent.lifted; nothing
# restarts.
#
# The 2 s are on the work clock (checks/clock/work-clock.sh), at a grain of 200 ms: the time the
# machine stood still isn't the kill's. The kill waits a second for the job that ignores TERM, so
# a standstill of the machine inside it is the kill's whole length longer (3976 ms on 2026-12-06,
# against 1059 to 1441 ms in 86 runs).
set -euo pipefail
source "$REPO_ROOT/checks/22-kill-switch-budgets-and-rate-limits/lib.sh"
# shellcheck source=../clock/work-clock.sh
source "$REPO_ROOT/checks/clock/work-clock.sh"
trap cleanup22 EXIT
work_clock "$W" 200

j() { jq -nc "$@"; }

opened() { # NAME TOKEN TARGET KEY: session_open; sets HO
  mj "$1" call --token "$2" session_open "$(j --arg t "$3" --arg k "$4" '{target: $t, open_key: $k}')"
  complete "$1"
  HO=$(jqr "$1" .sc.handle)
}

started() { # NAME TOKEN HANDLE CMD [EXTRA]: shell_run with yield_ms 0 (EXTRA: more JSON arguments); sets JO
  local extra=${5:-}
  [[ -n $extra ]] || extra='{}'
  mj "$1" call --token "$2" shell_run "$(j --arg h "$3" --arg c "$4" --argjson x "$extra" '{handle: $h, cmd: $c, yield_ms: 0} + $x')"
  complete "$1"
  JO=$(job_of "$1")
}

# A call sent in the background, to be in flight when the kill lands: W/NAME.json is its answer, and
# W/NAME.at a reading of the work clock taken as it ended, to time it from the kill
# (ended_by_the_kill).
in_flight() { # NAME ARGS...
  local name=$1 rc=0
  shift
  m21 "$@" >"$W/$name.json" 2>"$W/$name.err" || rc=$?
  work_ms >"$W/$name.at"
  return "$rc"
}

# The call in flight NAME ended agent_killed, within T10's 2 s of the kill being sent (KSENT, on
# the work clock), as the kill's own answer: not at its own timeout. Timed from the kill, not from
# its sending, which comes before the rest of the agent's work is made.
#
# And it was in flight: sent before the kill was. Its own .ms (the client's, from its sending to
# its answer) is longer than the time from the kill's sending to its end, which a call that came
# after the kill, refused on arrival as every later call is, wouldn't be. The second after SENT is
# what puts it there; this says so when it didn't (the rest of the agent's work, between the two,
# is quick since its calls share one Python). The reading at its end is taken after its client
# has ended and KSENT before the kill's has started, so the time it is compared with errs long.
ended_by_the_kill() { # NAME PID
  wait "$2" || fail "the call in flight $1 failed: $(tail -c 400 "$W/$1.err")"
  jqe "$1" '.status == 200 and .is_error == true and .sc.code == "agent_killed"'
  local ms=$(($(<"$W/$1.at") - KSENT))
  ((ms < 2000)) || fail "the call in flight $1 ended $ms ms of the machine's work after the kill was sent, want < 2000"
  local before
  before=$(jq -r --argjson since "$ms" '.ms - $since | floor' "$W/$1.json")
  ((before > 0)) ||
    fail "the call $1 wasn't in flight when the kill was sent: it took $(jqr "$1" .ms) ms from its sending, and ended $ms ms after the kill's"
  echo "the call in flight $1 was sent at least $before ms before the kill, and ended $ms ms after it"
}

# The live processes of this check's own target (the test sshd's, which have its HOME) whose
# command line is CMD. Not `pgrep -fx CMD`, which reads the whole machine: two check runs go side
# by side, and the other's kill.sh has a `sleep 609` of its own.
target_runs() { # CMD
  local p
  for p in $(environ_pids "HOME=$SSHD_DIR/home"); do
    if [[ $(tr '\0' ' ' 2>/dev/null <"/proc/$p/cmdline") == "$1 " ]]; then return 0; fi
  done
  return 1
}

adapters_are() { [[ $(pgrep -P "$SALSA_PID" -cf 'salsa adapter' || true) == "$1" ]]; }
none_for() { [[ $(adapters_of "$@") == 0 ]]; }

STATE=$W/login
conn_env
# This script's 23 `mj` requests go to one mcp21.py, each in its turn, as before. The two calls in
# flight (`m21 … &`, in_flight) each start their own, as a client that waits beside the kill does.
m21_serve
HOME_T=$SSHD_DIR/home
tagged prod-ssh ops prod
sshd_allow q-ssh
tcli add-q target add q-ssh --host 127.0.0.1 --port "$SSHD_PORT" --user "$SSHD_USER" \
  --host-key "$SSHD_HOSTKEY" --role ops --max-sessions 2 --replace
want_rc add-q 0
mint km "$ALICE" killme shell_run,shell_write,wait_event dev-ssh,lab-ssh,prod-ssh,q-ssh
T=$CT
TP=$(tp "$CT_ID" "$AU")
mint ky "$ALICE" bystander shell_run,wait_event dev-ssh
T2=$CT
mint kb "$BOB" bobs shell_run,wait_event lab-ssh
TB=$CT

# 1. Work for the agent, and for two others.
opened o1 "$T" dev-ssh k1
H1=$HO
started r1 "$T" "$H1" "sleep 601"
J1=$JO
# The calls in flight when the kill lands, sent now so that the rest of the work is made while
# they reach the edge: the kill comes at least 1 s after they were sent (SENT, below).
in_flight inflight call --token "$T" wait_event "$(j --arg h "$H1" --arg job "$J1" '{handle: $h, job: $job, timeout_ms: 20000}')" &
INFLIGHT=$!
bg_add "$INFLIGHT"
in_flight unrecorded call --token "$T" shell_run "$(j --arg h "$H1" '{handle: $h, cmd: "sleep 609", yield_ms: 20000, run_id: "lane2"}')" &
UNRECORDED=$!
bg_add "$UNRECORDED"
SENT=$(stamp)
started rt "$T" "$H1" "sleep 602" '{"tty": true}'
JT=$JO
started ri "$T" "$H1" "trap '' TERM; sleep 603"
JI=$JO
opened o2 "$T" lab-ssh k2
H2=$HO
started rd "$T" "$H2" "sleep 604"
JD=$JO
mj c2 call --token "$T" session_close "$(j --arg h "$H2" '{handle: $h}')"
complete c2
opened o3 "$T" q-ssh k3
H3=$HO
started rq1 "$T" "$H3" "sleep 605"
JQ1=$JO
rm -f "$HOME_T/p22-queued"
started rq2 "$T" "$H3" "echo ran >'$HOME_T/p22-queued'"
jqe rq2 '.sc.status == "queued"'
JQ2=$JO
opened o4 "$T" prod-ssh k4
H4=$HO
mj h4 call --token "$T" shell_run "$(j --arg h "$H4" '{handle: $h, cmd: "echo held"}')"
needs_confirm h4
AP4=$AP
opened b1 "$T2" dev-ssh kb1
HB1=$HO
started rb1 "$T2" "$HB1" "sleep 606"
JB1=$JO
opened b2 "$TB" lab-ssh kb2
HB2=$HO
started rb2 "$TB" "$HB2" "sleep 607"
JB2=$JO
until_alive 10 "$J1" "$JT" "$JI" "$JD" "$JQ1" "$JB1" "$JB2"
until_ok 10 target_runs 'sleep 609' || fail "the in-flight shell_run's job never started"
LEFT=$((1000 - $(ms_since "$SENT")))
((LEFT <= 0)) || sleep "$(printf '0.%03d' "$LEFT")"
started r0 "$T" "$H1" "sleep 608"
J0=$JO
echo "ok: the agent's work, and two others'"

# 2. Kill from the page. Its .ms, less what the machine stood still meanwhile (PAUSED, read around
# the client's whole life, so around .ms), is the kill's time.
mark
KSENT=$(work_ms)
PAUSED=$(work_paused)
aj k1 kill --cookie="$ALICE" "$TP"
PAUSED=$(($(work_paused) - PAUSED))
((PAUSED == 0)) || echo "the machine stood still for $PAUSED ms while the kill was answered: not the kill's time"
jqe k1 '.status == 200 and .ms - $paused < 2000
  and (.body | keys_unsorted == ["agent", "kind", "name", "kill", "at", "by", "by_who", "reason", "done_at", "sessions", "jobs", "unreached"])
  and (.body.kill | type == "number") and .body.by == $au and .body.reason == ""
  and (.body.done_at | type == "string") and .body.sessions == 3 and .body.jobs == 7
  and .body.unreached == []
  and .body.agent == $tp and .body.kind == "connector" and .body.name == "killme"' \
  --arg au "$AU" --arg tp "$TP" --argjson paused "$PAUSED"
KILL=$(jqr k1 .body.kill)
# The agent as alice's list shows it once the kill answered: nothing open, killed by her, liftable.
aj k1t tokens --cookie="$ALICE"
jqe k1t '.status == 200 and any(.body.items[]; .agent == $tp and .sessions == 0 and .jobs == 0
  and (.killed | keys_unsorted == ["kill", "at", "by", "by_who", "reason", "liftable"])
  and .killed.kill == $k[0].body.kill and .killed.at == $k[0].body.at and .killed.by == $au
  and .killed.liftable == true)' --arg au "$AU" --arg tp "$TP" --slurpfile k "$W/k1.json"
all_gone "$J1" "$JT" "$JI" "$J0" "$JD" "$JQ1"
! target_runs 'sleep 609' || fail "the job of the shell_run in flight, never recorded, still runs"
echo "ok: the kill answered in $(jqr k1 .ms) ms, every job's processes gone"

# The log: what each target stopped (the job that ignores TERM needed KILL), and the outcome.
loglines 'agent jobs stopped' >"$W/stopped.jsonl"
jq -se --arg a "$TP" 'any(.[]; .agent == $a and .target == "dev-ssh" and (.stopped | tostring) == "5" and (.forced | tostring) == "1")
  and any(.[]; .agent == $a and .target == "lab-ssh" and (.stopped | tostring) == "1" and (.forced | tostring) == "0")
  and any(.[]; .agent == $a and .target == "q-ssh" and (.stopped | tostring) == "1")' "$W/stopped.jsonl" >/dev/null ||
  fail "the 'agent jobs stopped' lines: $(head -c 900 "$W/stopped.jsonl")"
since_has 'agent killed' "agent=\"?$(regex_quote "$TP")" "kill=\"?$KILL"
since_has 'agent kill enforced' "agent=\"?$(regex_quote "$TP")" 'sessions="?3' 'jobs="?7'

# Sessions: closed, killed, their adapters gone; no kill session left; the bystanders' still there.
until_ok 5 none_for "$H1" "$H3" "$H4" || fail "an adapter of the killed agent's sessions still runs"
until_ok 5 adapters_are 2 || fail "$(pgrep -P "$SALSA_PID" -cf 'salsa adapter' || true) adapters run, want the bystanders' 2"
for h in "$H1" "$H3" "$H4"; do
  audit_has session.closed '.' "^$(session_of "$h")\$" '.reason == "killed"'
done
audit_has session.closed '.' "^$(session_of "$H2")\$" '.reason == "closed"'
# The queued job: the kill dropped it (the adapter says so), its session's adapter is gone (above),
# so nothing is left that could run it; and it didn't run.
since_has 'queued job dropped by the kill' "job=\"?$(regex_quote "$JQ2")" || fail "no line says the kill dropped the queued job $JQ2"
[[ ! -e $HOME_T/p22-queued ]] || fail "the queued job ran after the kill"
mj ap1 approval --cookie="$ALICE" "$AP4"
jqe ap1 '.status == 200 and .body.status == "expired"'
ended_by_the_kill inflight "$INFLIGHT"
ended_by_the_kill unrecorded "$UNRECORDED"
echo "ok: sessions killed, the queued job never ran, the approval expired, the calls in flight refused"

# 3. Every later call is refused first, and the others' work goes on.
mj n1 call --token "$T" session_open '{"target":"dev-ssh","open_key":"k5"}'
jqe n1 '.status == 200 and .result_type == "complete" and .is_error == true
  and (.sc | keys_unsorted == ["code", "message", "retryable"]) and .sc.code == "agent_killed" and .sc.retryable == false
  and (.sc.message | startswith("agent " + $tp + " was killed at ") and endswith("; its calls are refused until a person lifts the kill"))
  and .text == ("error code=agent_killed retryable=false: " + .sc.message)' --arg tp "$TP"
mj n2 call --token "$T" fs_read "$(j --arg h "$H1" '{handle: $h, path: "/etc/passwd"}')"
tool_err n2 agent_killed
op mcp --token "$T" tools/list '{}' >"$W/tl.json" 2>"$W/tl.err" || fail "tools/list failed: $(tail -c 400 "$W/tl.err")"
jqe tl '.status == 200 and (.body.result.tools | type == "array" and length > 0)'
job_alive "$JB1" || fail "alice's other token's job was stopped"
job_alive "$JB2" || fail "bob's job was stopped"
mj b3 call --token "$T2" wait_event "$(j --arg h "$HB1" --arg job "$JB1" '{handle: $h, job: $job, timeout_ms: 0}')"
complete b3
audit_has agent.killed "^$AU\$" "^$(regex_quote "$TP")\$" ".kill == $KILL and .reason == \"\""
# The list while it is killed, the lift and the list after it had nothing between them but the
# checks of their answers: the three are made in turn by one agents22.py (ajs), and checked as before.
ajq g1 tokens --cookie="$ALICE"
ajq l1 lift --cookie="$ALICE" "$TP"
ajq g2 tokens --cookie="$ALICE"
ajs
jqe g1 '.status == 200 and any(.body.items[]; .agent == $tp and .sessions == 0 and .jobs == 0
  and .killed.kill == ($k | tonumber) and .killed.by == $au and .killed.reason == "" and .killed.liftable == true)' \
  --arg tp "$TP" --arg au "$AU" --arg k "$KILL"
echo "ok: later calls agent_killed, tools/list served, the other agents untouched"

# 4. Lift: calls are served again; nothing restarts.
jqe l1 '.status == 204 and .body == ""'
jqe g2 '.status == 200 and any(.body.items[]; .agent == $tp and .killed == null)' --arg tp "$TP"
opened n3 "$T" dev-ssh k6
all_gone "$J1" "$JT" "$JI" "$J0" "$JD" "$JQ1"
! target_runs 'sleep 609' || fail "the never-recorded job runs again after the lift"
[[ ! -e $HOME_T/p22-queued ]] || fail "the queued job ran after the lift"
mj ap2 approval --cookie="$ALICE" "$AP4"
jqe ap2 '.status == 200 and .body.status == "expired"'
audit_has agent.lifted "^$AU\$" "^$(regex_quote "$TP")\$" ".kill == $KILL"
kill_rows "$TP" >"$W/rows.jsonl"
jq -se --arg au "$AU" --argjson k "$KILL" 'length == 2
  and .[0][0] == $k and .[0][1] == "kill" and .[0][2] == $au and .[0][3] == "" and (.[0][4] | type == "number")
  and (.[0][5] | fromjson) == {"sessions": 3, "jobs": 7, "unreached": []}
  and .[1][1] == "lift" and .[1][2] == $au and (.[1][4] | type == "number") and .[1][5] == null' "$W/rows.jsonl" >/dev/null ||
  fail "the kills rows: $(cat "$W/rows.jsonl")"
echo "ok: lifted; calls served again, nothing restarted"
