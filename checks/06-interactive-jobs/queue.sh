#!/usr/bin/env bash
# Gate 06: jobs beyond max_sessions queue. The test sshd allows 3 sessions per connection and
# dev-ssh has max_sessions 3, so a session runs at most two jobs at once (one channel stays free
# for short scripts). Queued jobs start in request order, one per freed slot, and none is lost; a
# queued job's result and rules; a queued shell_run's wait; polls and signals while the slots are
# full; the CLI's queued line; idling with queued jobs; closing a session drops its queued jobs;
# and shutdown answers a waiting queued request (how fast is the `queue-stop` measure's,
# queue-stop.sh). Any channel the target refuses would be a 503, and fail the check.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap jobs_cleanup EXIT
env06 3 3
open_session
nl=$'\n'

# 1. In order, one at a time: J1 holds one slot, and six jobs take turns on the other.
run_job '{"cmd":"sleep 30","login":false,"yield_ms":0}'
[[ $ST == running ]] || fail "the first job is $ST"
J1=$J
chain=()
# Each job writes when it started, on the machine's clock (gate 00's mono_ms says why).
for i in 2 3 4 5 6 7; do
  run_job "$(jq -nc --arg c "echo $i \$(cut -d' ' -f1 /proc/uptime) >>\"\$HOME/order\"; sleep 0.5" '{cmd: $c, login: false, yield_ms: 0}')"
  chain+=("$J")
  want=queued
  if [[ $i == 2 ]]; then want=running; fi
  [[ $ST == "$want" ]] || fail "job $i is $ST, want $want: $(cat "$RESP")"
done

# A queued job's result, and what it refuses. It has no spool directory yet.
q=${chain[5]}
write_job '{"yield_ms":0}' "$q"
jq -e '.status == "queued" and .exit_code == null and .timed_out == false and .offset == 0 and .next_offset == 0
  and .head == "" and .tail == "" and .omitted == null and .screen == null' "$RESP" >/dev/null ||
  fail "a queued job's result: $(cat "$RESP")"
api POST "/sessions/$H/jobs/$q" '{"offset":1}'
expect 400 out_of_bounds false
api POST "/sessions/$H/jobs/$q" '{"chars":"x"}'
expect 409 precondition_failed false
api POST "/sessions/$H/jobs/$q" '{"signal":"TERM"}'
expect 409 precondition_failed false
api POST "/sessions/$H/jobs/$q" '{"view":"screen"}'
expect 409 precondition_failed false
[[ ! -e $SPOOL/$q ]] || fail "queued job $q already has a spool directory"

# A signal (a short script on the target) goes through at once while both slots are busy and jobs
# are queued: one channel is kept for it. CONT leaves the sleep running.
t0=$(stamp)
write_job '{"signal":"CONT","yield_ms":0}' "$J1"
ms=$(ms_since "$t0")
((ms < 2000)) || fail "a signal took $ms ms while the slots were full"
jq -e '.status == "running"' "$RESP" >/dev/null || fail "J1 is $(jq -r .status "$RESP")"

write_job '{"yield_ms":20000}' "$q"
for j in "${chain[@]}"; do
  write_job '{"yield_ms":0}' "$j"
  jq -e '.status == "exited" and .exit_code == 0' "$RESP" >/dev/null || fail "chain job $j: $(cat "$RESP")"
done
awk 'NR == 1 { if ($1 != 2) exit 1; n = $1; prev = $2; next }
     { if ($1 != n + 1 || $2 - prev < 0.45) exit 1; n = $1; prev = $2 }
     END { if (n != 7) exit 1 }' "$TARGET_HOME/order" ||
  fail "the queued jobs didn't start in order, one after another: $(cat "$TARGET_HOME/order")"
write_job '{"signal":"KILL","yield_ms":5000}' "$J1"
jq -e '.status == "exited" and .exit_code == 137' "$RESP" >/dev/null || fail "J1 after KILL: $(cat "$RESP")"

# 2. A queued shell_run's wait covers its start: it returns once the job has run.
run_job '{"cmd":"sleep 2","login":false,"yield_ms":0}'
run_job '{"cmd":"sleep 2","login":false,"yield_ms":0}'
t0=$(stamp)
run_job '{"cmd":"echo ten","login":false,"yield_ms":10000}'
ms=$(ms_since "$t0")
jq -e --arg h "ten$nl" '.status == "exited" and .exit_code == 0 and .head == $h' "$RESP" >/dev/null ||
  fail "a queued shell_run returned $(cat "$RESP")"
((ms >= 1000 && ms < 8000)) || fail "a shell_run queued for about 2 s returned after $ms ms"

# 3. None lost: twelve shell_runs at once. Each has auth headers of its own, made first.
pids=()
for i in $(seq 12); do
  auth_headers POST "$API/sessions/$H/jobs" "$W/p$i.auth"
done
for i in $(seq 12); do
  body=$(jq -nc --arg c "echo n$i; sleep 0.2" '{cmd: $c, login: false, yield_ms: 0}')
  curl -sS -k -o "$W/p$i.json" -w '%{http_code}' -X POST -H "@$W/p$i.auth" \
    -H 'Content-Type: application/json' --data-binary "$body" "$API/sessions/$H/jobs" >"$W/p$i.status" &
  pids+=($!)
done
for p in "${pids[@]}"; do wait "$p" || fail "a concurrent shell_run's curl failed"; done
for i in $(seq 12); do
  [[ $(cat "$W/p$i.status") == 201 ]] || fail "concurrent shell_run $i: HTTP $(cat "$W/p$i.status"): $(cat "$W/p$i.json")"
  write_job '{"yield_ms":30000}' "$(jq -r .job "$W/p$i.json")"
  jq -e --arg h "n$i$nl" '.status == "exited" and .exit_code == 0 and .head == $h' "$RESP" >/dev/null ||
    fail "concurrent job $i: $(cat "$RESP")"
done

# 4. The CLI's queued line. Its session (open_key cli:dev-ssh) has two slots too.
cli a exec --json --yield-ms 0 dev-ssh -- 'sleep 30'
want_rc a 75
A=$(jq -r .ref "$W/a.out")
cli b exec --json --yield-ms 0 dev-ssh -- 'sleep 30'
want_rc b 75
B=$(jq -r .ref "$W/b.out")
cli c exec --yield-ms 0 dev-ssh -- 'echo from-the-queue'
want_rc c 75
re='^salsa: job (dev-ssh:j-[0-9a-f]{24}) is queued; continue with: salsa job dev-ssh:j-[0-9a-f]{24} --offset 0$'
[[ $(cat "$W/c.err") =~ $re ]] || fail "the queued line: $(cat "$W/c.err")"
C=${BASH_REMATCH[1]}
[[ $(cat "$W/c.err") == "salsa: job $C is queued; continue with: salsa job $C --offset 0" ]] ||
  fail "the queued line names another job: $(cat "$W/c.err")"
[[ ! -s $W/c.out ]] || fail "a queued job printed output: $(cat "$W/c.out")"
cli d job --signal KILL "$A"
want_rc d 137
cli e job --yield-ms 10000 "$C"
want_rc e 0
[[ $(cat "$W/e.out") == from-the-queue ]] || fail "the queued job printed $(cat "$W/e.out")"
cli f job --signal KILL "$B"
want_rc f 137

# 5. A session with queued jobs doesn't idle out; once its queue is empty, it does. An idle
# session suspends, keeping its handle: so the session stays listed, and the log's
# `suspending it` says when it idled out.
open_session '{"target":"dev-ssh","idle_ttl_ms":1000}'
H2=$H
run_job '{"cmd":"sleep 3","login":false,"yield_ms":0}'
run_job '{"cmd":"sleep 3","login":false,"yield_ms":0}'
run_job '{"cmd":"echo ran >\"$HOME/idle-ran\"","login":false,"yield_ms":0}'
[[ $ST == queued ]] || fail "the third job on the idle session is $ST"
listed() {
  api GET /sessions
  jq -e --arg h "$H2" 'any(.sessions[]; .handle == $h)' "$RESP" >/dev/null
}
idled2() { grep -q "agent{handle=$H2}: salsa_edge::agent: agent session idle for 1s; suspending it" "$SALSA_STATE/stderr"; }
sleep 2
listed || fail "a session with a queued job ended"
! idled2 || fail "a session with a queued job idled out (suspended)"
wait_for 6 test -e "$TARGET_HOME/idle-ran" || fail "the queued job on the idle session never ran"
wait_for 4 idled2 || fail "the session didn't idle out (suspend) once its queue was empty"
listed || fail "the suspended session left GET /sessions"

# 6. Closing a session drops its queued jobs: they never start, and leave nothing on the target.
open_session
H3=$H
run_job '{"cmd":"sleep 30","login":false,"yield_ms":0}'
D1=$J
run_job '{"cmd":"sleep 30","login":false,"yield_ms":0}'
D2=$J
run_job '{"cmd":"echo x >\"$HOME/never\"","login":false,"yield_ms":0}'
D3=$J
[[ $ST == queued ]] || fail "the third job is $ST"
api DELETE "/sessions/$H3"
expect 204
open_session
for j in "$D1" "$D2"; do
  write_job '{"signal":"KILL","yield_ms":5000}' "$j"
  jq -e '.status == "exited" and .exit_code == 137' "$RESP" >/dev/null || fail "job $j after KILL: $(cat "$RESP")"
done
sleep 1.5
[[ ! -e $TARGET_HOME/never && ! -e $SPOOL/$D3 ]] || fail "a queued job of a closed session ran"
api POST "/sessions/$H/jobs/$D3" '{"yield_ms":0}'
expect 404 not_found false

# 7. Shutdown with a queued request waiting: the request returns with the queued line because
#    salsa serve shuts down (its own wait is two minutes, and the jobs ahead of it sleep for
#    five), salsa serve stops with status 0, and the queued job never starts. Every wait here is a
#    deadline for what the step needs, not a limit: how fast the shutdown must be (salsa serve gone
#    within 2 s of SIGTERM, the request answered within 2.5 s) is the `queue-stop` measure's
#    (queue-stop.sh), which has the machine to itself. This check runs beside builds, whose
#    writes can hold up this server's own (its log, its recordings, its database) for seconds.
cli g exec --json --yield-ms 0 dev-ssh -- 'sleep 300'
want_rc g 75
cli h exec --json --yield-ms 0 dev-ssh -- 'sleep 300'
want_rc h 75
queued_lines() { grep -c 'salsa::adapter: job queued job=' "$SALSA_STATE/stderr" || true; }
gone() { ! alive "$1"; }
was=$(queued_lines)
"$SALSA_BIN" exec --yield-ms 120000 dev-ssh -- 'echo x >"$HOME/after-shutdown"' >"$W/i.out" 2>"$W/i.err" </dev/null &
ipid=$!
# The request is waiting once its job is queued, which the adapter logs.
waiting() { (($(queued_lines) > was)); }
wait_for 30 waiting || fail "the third salsa exec's job wasn't queued within 30 s: $(cat "$W/i.err")"
kill -TERM "$SALSA_PID"
wait_for 60 gone "$ipid" || fail "a queued salsa exec was still waiting 60 s after salsa serve's SIGTERM"
rc=0
wait "$ipid" || rc=$?
[[ $rc == 75 ]] || fail "a queued salsa exec waiting through the shutdown exited $rc: $(cat "$W/i.err")"
re='^salsa: job dev-ssh:j-[0-9a-f]{24} is queued; continue with: '
[[ $(cat "$W/i.err") =~ $re ]] || fail "the line at shutdown: $(cat "$W/i.err")"
wait_for 60 gone "$SALSA_PID" ||
  fail "salsa serve was still running 60 s after SIGTERM with a queued request waiting: $(tail -n 20 "$SALSA_STATE/stderr")"
rc=0
wait "$SALSA_PID" || rc=$?
SALSA_PID=""
[[ $rc == 0 ]] || fail "salsa serve exited $rc after SIGTERM with a queued request waiting"
sleep 1
[[ ! -e $TARGET_HOME/after-shutdown ]] || fail "a queued job started after its session ended"
echo ok
