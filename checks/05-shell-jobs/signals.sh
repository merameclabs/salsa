#!/usr/bin/env bash
# Gate 05: signals reach the job's process group; STOP and CONT; signals after the end; timeouts
# (TERM, then KILL 2 s later); stdin writes and EOF; precondition_failed without stdin; and
# chars stay out of the log.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap jobs_cleanup EXIT
jobs_env

# start NAME CMD: a job that keeps running, and its process group on the target; sets J, REF.
start() {
  cli "$1" exec --json --yield-ms 0 dev-ssh -- "$2"
  want_rc "$1" 75
  J=$(jq -r .job "$W/$1.out")
  REF=dev-ssh:$J
  wait_for 5 job_leader "$J" >/dev/null || fail "job $J ($2) never led its own session"
}

# INT, TERM, HUP and KILL end the shell and its foreground child, with 128 + the signal.
for pair in INT:130 TERM:143 HUP:129 KILL:137; do
  sig=${pair%:*} want=${pair#*:}
  start "s$sig" 'sleep 3301; echo after'
  t0=$(stamp)
  cli "k$sig" job --json --signal "$sig" --yield-ms 5000 "$REF"
  ms=$(ms_since "$t0")
  want_rc "k$sig" "$want"
  jq -e --argjson c "$want" '.status == "exited" and .exit_code == $c and .timed_out == false and (.head | contains("after") | not)' \
    "$W/k$sig.out" >/dev/null || fail "$sig gave $(cat "$W/k$sig.out")"
  ((ms < 2000)) || fail "$sig took $ms ms to end the job"
  wait_for 3 no_job_procs "$J" || fail "processes of job $J outlived $sig"
done

# --signal takes SIGINT and int too; an unknown name is the API's invalid_request.
start sform 'sleep 3302'
cli kform job --signal sigint --yield-ms 5000 "$REF"
want_rc kform 130
cli kbad job --signal BOGUS "$REF"
want_rc kbad 125
grep -q '^salsa: invalid_request: ' "$W/kbad.err" || fail "an unknown signal printed $(cat "$W/kbad.err")"

# A signal to an ended job changes nothing: its result is the final state.
cli kend job --json --signal TERM "$REF"
want_rc kend 130
jq -e '.status == "exited" and .exit_code == 130' "$W/kend.out" >/dev/null || fail "a signal after the end gave $(cat "$W/kend.out")"

# STOP holds the job, and CONT lets it finish.
start sstop 'for i in 1 2 3 4 5 6 7 8; do echo $i; sleep 0.2; done'
cli kstop job --json --signal STOP --yield-ms 0 "$REF"
want_rc kstop 75
sleep 0.5
cli held1 job --json --yield-ms 0 "$REF"
sleep 1
cli held2 job --json --yield-ms 1000 "$REF"
want_rc held2 75
[[ $(jq .next_offset "$W/held1.out") == $(jq .next_offset "$W/held2.out") ]] || fail "a stopped job kept writing"
cli kcont job --json --signal CONT --yield-ms 10000 "$REF"
want_rc kcont 0
[[ $(jq -j .head "$W/kcont.out") == $(seq 1 8) ]] || fail "after CONT the job wrote $(jq -j .head "$W/kcont.out")"

# timeout_ms: TERM at the deadline (exit 124 from the CLI, timed_out in the result).
t0=$(stamp)
cli t1 exec --json --timeout-ms 1000 dev-ssh -- 'echo a; sleep 3303'
ms=$(ms_since "$t0")
want_rc t1 124
jq -e '.status == "exited" and .timed_out == true and .exit_code == 143 and .head == "a\n"' "$W/t1.out" >/dev/null ||
  fail "a timed-out job gave $(cat "$W/t1.out")"
((ms >= 900 && ms < 3500)) || fail "a 1000 ms timeout ended the job after $ms ms"
cli t2 exec --timeout-ms 1000 dev-ssh -- 'sleep 3304'
want_rc t2 124
[[ $(cat "$W/t2.err") =~ ^salsa:\ job\ dev-ssh:j-[0-9a-f]{24}\ timed\ out\ and\ was\ stopped\ \(exit\ 143\)$ ]] ||
  fail "the timeout line is: $(cat "$W/t2.err")"

# …and KILL 2 s later for a job that ignores TERM.
t0=$(stamp)
cli t3 exec --json --timeout-ms 1000 dev-ssh -- 'trap "" TERM; sleep 3305'
ms=$(ms_since "$t0")
want_rc t3 124
jq -e '.timed_out == true and .exit_code == 137' "$W/t3.out" >/dev/null || fail "a job ignoring TERM gave $(cat "$W/t3.out")"
((ms >= 2800 && ms < 5500)) || fail "KILL came $ms ms after the start; want about 3000"

# stdin: writes arrive in order, and EOF closes it after them.
secret="salsa-gate-chars-$RANDOM$RANDOM"
cli i1 exec --json --open-stdin --yield-ms 300 dev-ssh -- 'read a; echo "got:${#a}"; cat; echo done'
want_rc i1 75
REF=$(jq -r .ref "$W/i1.out")
cli i2 job --json --chars "$secret"$'\n' --yield-ms 1000 "$REF"
want_rc i2 75
jq -e --arg n "got:${#secret}" '.head == ($n + "\n")' "$W/i2.out" >/dev/null || fail "the first write gave $(cat "$W/i2.out")"
cli i3 job --json --chars $'x\ny\n' --eof --yield-ms 5000 "$REF"
want_rc i3 0
jq -e --arg n "got:${#secret}" '.head == ($n + "\nx\ny\ndone\n")' "$W/i3.out" >/dev/null || fail "EOF gave $(cat "$W/i3.out")"
cli i4 job --chars z "$REF"
want_rc i4 125
grep -q '^salsa: precondition_failed: ' "$W/i4.err" || fail "a write to an ended job printed $(cat "$W/i4.err")"

# 50,000 bytes in one write, then EOF.
cli w1 exec --json --open-stdin --yield-ms 0 dev-ssh -- 'wc -c | tr -d " "'
REF=$(jq -r .ref "$W/w1.out")
cli w2 job --json --chars "$(head -c 50000 /dev/zero | tr '\0' a)" --eof --yield-ms 5000 "$REF"
want_rc w2 0
[[ $(jq -r .head "$W/w2.out") == 50000 ]] || fail "a 50,000-byte write gave $(cat "$W/w2.out")"

# Without --open-stdin, writes and EOF are refused, and the job runs on.
start nost 'sleep 3306'
cli n1 job --chars x "$REF"
want_rc n1 125
grep -q '^salsa: precondition_failed: ' "$W/n1.err" || fail "a write without stdin printed $(cat "$W/n1.err")"
cli n2 job --eof "$REF"
want_rc n2 125
cli n3 job --json --yield-ms 0 "$REF"
want_rc n3 75
"$SALSA_BIN" job --signal KILL --yield-ms 3000 "$REF" >/dev/null 2>&1 || true

if grep -qF "$secret" "$SALSA_STATE/stderr"; then fail "the server's log holds chars"; fi
echo ok
