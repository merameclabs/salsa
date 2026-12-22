#!/usr/bin/env bash
# Gate 05: with [jobs] ttl_s = 2, the next shell_run removes a finished job's spool
# directory once its exit is older than that, keeps a running job's, and the removed job is
# not_found.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap jobs_cleanup EXIT
jobs_env $'[jobs]\nttl_s = 2'

cli r exec --json --yield-ms 0 dev-ssh -- 'sleep 3501'
want_rc r 75
JR=$(jq -r .job "$W/r.out")
cli a exec --json dev-ssh -- 'echo old'
want_rc a 0
JA=$(jq -r .job "$W/a.out")
[[ -d $SPOOL/$JA ]] || fail "the finished job has no spool directory"
sleep 3.5
cli b exec --json dev-ssh -- 'echo new'
want_rc b 0
JB=$(jq -r .job "$W/b.out")
gone() { [[ ! -e $SPOOL/$JA ]]; }
wait_for 3 gone || fail "an expired job's spool directory is still there"
[[ -d $SPOOL/$JB ]] || fail "the new job's spool directory went too"
[[ -d $SPOOL/$JR ]] || fail "a running job's spool directory was removed"
cli c job "dev-ssh:$JA"
want_rc c 125
grep -q '^salsa: not_found: ' "$W/c.err" || fail "a removed job printed $(cat "$W/c.err")"
cli d job --json --yield-ms 0 "dev-ssh:$JR"
want_rc d 75
"$SALSA_BIN" job --signal KILL --yield-ms 3000 "dev-ssh:$JR" >/dev/null 2>&1 || true
echo ok
