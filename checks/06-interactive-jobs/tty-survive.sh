#!/usr/bin/env bash
# Gate 06: a tty job's screen survives its adapter and the gateway. After a kill -9 of the
# adapter, and after a restart of salsa serve, a new session rebuilds the same screen from the
# spool, and keys still reach the job. A tty job that ended while no gateway ran shows its final
# screen.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap jobs_cleanup EXIT
jobs_env

cli a exec --json --tty --cols 60 --rows 12 --no-login --yield-ms 2000 dev-ssh -- sh "$FIXTURE"
want_rc a 75
REF=$(jq -r .ref "$W/a.out")
J=$(jq -r .job "$W/a.out")
cli b job --json --screen --chars x --yield-ms 1000 "$REF"
want_rc b 75
jq -e '.screen.lines[6] == "last key: 78" and .screen.cursor.row == 11' "$W/b.out" >/dev/null ||
  fail "the fixture after x: $(cat "$W/b.out")"
S1=$(jq -c .screen "$W/b.out")

# 1. kill -9 of the adapter.
pkill -KILL -P "$SALSA_PID" -f 'salsa adapter'
wait_for 3 adapters_are 0 || fail "the adapter survived kill -9"
cli c job --json --screen --yield-ms 0 "$REF"
want_rc c 75
jq -e --argjson s "$S1" --argjson n "$(wc -c <"$SPOOL/$J/out")" '.screen == $s and .next_offset == $n' "$W/c.out" >/dev/null ||
  fail "after the adapter's kill the screen is $(jq -c '{next_offset, screen}' "$W/c.out"); want $S1"
cli d job --json --screen --chars y --yield-ms 1000 "$REF"
want_rc d 75
jq -e '.screen.lines[6] == "last key: 79" and .screen.cursor.row == 11' "$W/d.out" >/dev/null ||
  fail "a key after the adapter's kill: $(cat "$W/d.out")"
S2=$(jq -c .screen "$W/d.out")

# 2. A restart of salsa serve. Restarts keep the state directory, as real ones do: the jobs' owners
#    are in its salsa.db.
salsa_stop || fail "salsa serve didn't stop within 2 s of SIGTERM"
SALSA_KEEP_STATE=1 salsa_start --config "$W/salsa.toml"
serve_env
cli e job --json --screen --yield-ms 0 "$REF"
want_rc e 75
jq -e --argjson s "$S2" '.screen == $s' "$W/e.out" >/dev/null ||
  fail "after the restart the screen is $(jq -c .screen "$W/e.out"); want $S2"

# 3. A tty job that ends while no gateway runs.
cli f exec --json --tty --no-login --yield-ms 0 dev-ssh -- 'sleep 2; printf done'
want_rc f 75
REF2=$(jq -r .ref "$W/f.out")
salsa_stop || fail "salsa serve didn't stop within 2 s of SIGTERM"
sleep 3
SALSA_KEEP_STATE=1 salsa_start --config "$W/salsa.toml"
serve_env
cli g job --json --screen --yield-ms 0 "$REF2"
want_rc g 0
jq -e '.status == "exited" and .exit_code == 0 and .screen.lines[0] == "done"' "$W/g.out" >/dev/null ||
  fail "the job that ended without a gateway: $(cat "$W/g.out")"

# 4. q still works.
cli h job --screen --chars q --yield-ms 10000 "$REF"
want_rc h 3
[[ "$(cat "$W/h.out"; echo .)" == "bye
." ]] || fail "after q: $(cat -A "$W/h.out")"
echo ok
