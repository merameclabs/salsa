#!/usr/bin/env bash
# Gate 06 measurement: how long a shutdown takes with a queued request waiting. Three rounds, each
# on a new salsa serve: an API session that ran a job, and the CLI's session with two jobs running
# and a third `salsa exec` waiting for its queued job. Then SIGTERM, and two times from it, each
# taken when this shell reaps the process: until the waiting `salsa exec` has returned (75, with
# the queued line), and until salsa serve has exited (0). Prints one JSON object on stdout with
# the slowest round of each; everything else goes to stderr.
#
# These limits aren't jobs.queue's (queue.sh, step 7): beside builds whose writes stall the disk,
# they would time the machine, not salsa serve. That check keeps what happens; this measure, which
# runs alone on main, keeps how fast.
set -euo pipefail
exec 3>&1 1>&2
source "$GATE_DIR/lib.sh"
trap jobs_cleanup EXIT

ROUNDS=3
DEADLINE_S=30
queued_lines() { grep -c 'salsa::adapter: job queued job=' "$SALSA_STATE/stderr" || true; }
waiting() { (($(queued_lines) > was)); }

stops=()
execs=()
for round in $(seq "$ROUNDS"); do
  env06 3 3
  open_session
  run_job '{"cmd":"echo hi","login":false,"yield_ms":5000}'
  [[ $ST == exited ]] || fail "round $round: the API session's job is $ST"
  cli g exec --json --yield-ms 0 dev-ssh -- 'sleep 300'
  want_rc g 75
  cli h exec --json --yield-ms 0 dev-ssh -- 'sleep 300'
  want_rc h 75
  was=$(queued_lines)
  "$SALSA_BIN" exec --yield-ms 120000 dev-ssh -- 'echo x >"$HOME/after-shutdown"' >"$W/i.out" 2>"$W/i.err" </dev/null &
  ipid=$!
  wait_for 30 waiting || fail "round $round: the third salsa exec's job wasn't queued within 30 s: $(cat "$W/i.err")"

  pid=$SALSA_PID
  # A shutdown that never ends is ended here, so the waits below return and the round fails.
  (
    sleep "$DEADLINE_S"
    kill -KILL "$pid" "$ipid" 2>/dev/null
  ) &
  dog=$!
  t0=$(stamp)
  kill -TERM "$pid"
  # Whichever ends first is reaped first (`wait -n` names it), and then the other.
  rc=0 reaped=""
  wait -n -p reaped "$ipid" "$pid" || rc=$?
  ms=$(ms_since "$t0")
  case $reaped in
    "$ipid")
      exec_ms=$ms exec_rc=$rc stop_rc=0
      wait "$pid" || stop_rc=$?
      stop_ms=$(ms_since "$t0")
      ;;
    "$pid")
      stop_ms=$ms stop_rc=$rc exec_rc=0
      wait "$ipid" || exec_rc=$?
      exec_ms=$(ms_since "$t0")
      ;;
    *) fail "round $round: wait reaped '$reaped' with status $rc: neither salsa exec ($ipid) nor salsa serve ($pid)" ;;
  esac
  SALSA_PID=""
  kill "$dog" 2>/dev/null || true
  wait "$dog" 2>/dev/null || true
  echo "round $round: salsa exec returned $exec_rc after $exec_ms ms, salsa serve exited $stop_rc after $stop_ms ms"
  [[ $stop_rc == 0 ]] ||
    fail "round $round: salsa serve exited $stop_rc, $stop_ms ms after SIGTERM (137: it was still running after $DEADLINE_S s): $(tail -n 20 "$SALSA_STATE/stderr")"
  [[ $exec_rc == 75 ]] || fail "round $round: the waiting salsa exec exited $exec_rc: $(cat "$W/i.err")"
  re='^salsa: job dev-ssh:j-[0-9a-f]{24} is queued; continue with: '
  [[ $(cat "$W/i.err") =~ $re ]] || fail "round $round: the line at shutdown: $(cat "$W/i.err")"
  [[ ! -e $TARGET_HOME/after-shutdown ]] || fail "round $round: the queued job started"
  stops+=("$stop_ms")
  execs+=("$exec_ms")
  target_kill
  sshd_stop
done

jq -cn --argjson rounds "$ROUNDS" --args '
  ($ARGS.positional | map(tonumber)) as $v
  | {rounds: $rounds, stop_ms: ($v[:$rounds] | max), exec_ms: ($v[$rounds:] | max),
     stop_ms_rounds: $v[:$rounds], exec_ms_rounds: $v[$rounds:]}' "${stops[@]}" "${execs[@]}" >&3
