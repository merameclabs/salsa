#!/usr/bin/env bash
# Gate 05: a job outlives a kill -9 of its adapter and a restart of the gateway; a waiting salsa
# exec returns 75 at shutdown; and a job whose wrapper died is lost.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap jobs_cleanup EXIT
jobs_env
continue_re='^salsa: job (dev-ssh:j-[0-9a-f]{24}) is still running; continue with: salsa job dev-ssh:j-[0-9a-f]{24} --offset [0-9]+$'

# 1. kill -9 of the adapter: its session ends, the job runs on, and a new session reads it to the
#    end.
cli a exec --json --yield-ms 500 dev-ssh -- 'for i in 1 2 3 4 5 6; do echo "tick $i"; sleep 0.5; done; exit 7'
want_rc a 75
REF=$(jq -r .ref "$W/a.out")
J=$(jq -r .job "$W/a.out")
api GET /sessions
h=$(jq -r '.sessions[] | select(.open_key == "cli:dev-ssh") | .handle' "$RESP")
[[ $(adapters) == 1 ]] || fail "$(adapters) adapters for one session"
pkill -KILL -P "$SALSA_PID" -f 'salsa adapter'
wait_for 3 adapters_are 0 || fail "the adapter survived kill -9"
expired() {
  api POST "/sessions/$h/jobs/$J" '{"yield_ms":0}'
  [[ $HTTP_STATUS == 410 ]]
}
wait_for 3 expired || fail "the dead adapter's handle answered HTTP $HTTP_STATUS: $(cat "$RESP")"
envelope session_expired false
cli b job --json --yield-ms 10000 "$REF"
want_rc b 7
jq -e '.status == "exited" and .exit_code == 7 and .head == ([range(1; 7)] | map("tick \(.)\n") | join(""))' \
  "$W/b.out" >/dev/null || fail "after the adapter's kill the job gave $(cat "$W/b.out")"
[[ $(cat "$SPOOL/$J/exit") == 7 ]] || fail "the spool's exit is $(cat "$SPOOL/$J/exit")"

# 2. Shutdown: a waiting salsa exec returns at once with the continue line, and the job outlives
#    the gateway's restart. No clock decides what the job is doing: its command says that it runs
#    ($HOME/running, the test sshd's home), and runs until the check lets it go ($HOME/go). A
#    fixed second before SIGTERM, and a job of three, assumed a machine that keeps up.
"$SALSA_BIN" exec --yield-ms 60000 dev-ssh -- ': >"$HOME/running"; while [ ! -e "$HOME/go" ]; do sleep 0.1; done; echo done; exit 5' \
  >"$W/c.out" 2>"$W/c.err" </dev/null &
cpid=$!
job_waits() { [[ -e $TARGET_HOME/running ]] || ! alive "$cpid"; }
wait_for 30 job_waits || fail "the waiting salsa exec's job didn't run within 30 s: $(cat "$W/c.err")"
[[ -e $TARGET_HOME/running ]] || fail "salsa exec ended before its job ran: $(cat "$W/c.err")"
t0=$(stamp)
salsa_stop || fail "salsa serve didn't stop within 2 s of SIGTERM with a request waiting"
rc=0
wait "$cpid" || rc=$?
ms=$(ms_since "$t0")
[[ $rc == 75 ]] || fail "a salsa exec waiting through the shutdown exited $rc: $(cat "$W/c.err")"
((ms < 2500)) || fail "the waiting salsa exec returned $ms ms after SIGTERM"
[[ $(cat "$W/c.err") =~ $continue_re ]] || fail "the continue line is: $(cat "$W/c.err")"
REF=${BASH_REMATCH[1]}
# The restart keeps the state directory, as a real one does: the job's owner is in its salsa.db.
SALSA_KEEP_STATE=1 salsa_start --config "$W/salsa.toml"
serve_env
cli d0 job --json --yield-ms 0 "$REF"
want_rc d0 75
jq -e '.status == "running" and .exit_code == null' "$W/d0.out" >/dev/null ||
  fail "after the restart, before it was let go, the job gave $(cat "$W/d0.out")"
: >"$TARGET_HOME/go"
cli d job --json --yield-ms 10000 "$REF"
want_rc d 5
jq -e '.status == "exited" and .exit_code == 5 and .head == "done\n"' "$W/d.out" >/dev/null ||
  fail "after the restart the job gave $(cat "$W/d.out")"

# 3. Lost: every process on the target dies at once, the wrapper included, so no exit status is
#    recorded.
cli e exec --json --yield-ms 0 dev-ssh -- 'sleep 3401'
want_rc e 75
J=$(jq -r .job "$W/e.out")
wait_for 5 job_leader "$J" >/dev/null || fail "job $J never started"
target_kill
[[ ! -e $SPOOL/$J/exit ]] || fail "the killed job recorded an exit status"
cli f job --json --yield-ms 3000 "dev-ssh:$J"
want_rc f 125
jq -e '.status == "lost" and .exit_code == null' "$W/f.out" >/dev/null || fail "the killed job is $(cat "$W/f.out")"
cli g job "dev-ssh:$J"
want_rc g 125
[[ $(cat "$W/g.err") == "salsa: job dev-ssh:$J was lost: it isn't running and left no exit status" ]] ||
  fail "the lost line is: $(cat "$W/g.err")"

# The target still works after all that.
cli h exec dev-ssh -- 'echo fine'
want_rc h 0
[[ $(cat "$W/h.out") == fine ]] || fail "a job after the kills printed $(cat "$W/h.out")"
echo ok
