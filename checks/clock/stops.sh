#!/usr/bin/env bash
# shellcheck disable=SC2034  # H, J and the _PIDs are read by the libs' helpers
# The helpers that wait or stop with a limit, other than clock.sh's, keep it on the machine's clock
# while the wall clock steps (checks/scratch/clock-lib.sh says how, and why): until_ok (gate 14),
# screen_until (06), gone_within (09), wait_gone (16), salsa_stop (00), vnc_stop (24) and rdp_stop
# (26). Once, with the wall clock stepping forwards: that none of them reads it (unread) shows that
# a step backwards can't hold one up either.
set -euo pipefail
source "$REPO_ROOT/checks/06-interactive-jobs/lib.sh"
source "$REPO_ROOT/checks/26-rdp-desktop/lib.sh"
source "$REPO_ROOT/checks/16-terminal-recording-and-playback/lib.sh"
source "$REPO_ROOT/checks/scratch/clock-lib.sh"
stepping 1000

# until_ok, as wait_for.
POLLS=0
until_ok 60 third || fail "until_ok 60 gave up at try $POLLS while the wall clock stepped forwards"
quick
t0=$(mono_ms)
if until_ok 5 never; then fail "until_ok 5 of what never comes was true"; fi
gave_up "until_ok 5" 5000 "$t0"
slow
unread "until_ok"

# screen_until polls a job's screen (gate 06): here api answers with a count of its calls.
RESP=$W/resp.json H=h J=j
api() {
  POLLS=$((POLLS + 1))
  echo "{\"polls\": $POLLS}" >"$RESP"
}
expect() { :; }
job_diag() { :; }
POLLS=0
screen_until 60 '.polls >= 3' || fail "screen_until 60 gave up while the wall clock stepped forwards"
quick
t0=$(mono_ms)
if (screen_until 5 false) 2>"$W/screen.err"; then fail "screen_until 5 of what never comes was true"; fi
grep -q "after 5 s, job" "$W/screen.err" || fail "screen_until 5 failed with: $(cat "$W/screen.err")"
gave_up "screen_until 5" 5000 "$t0"
slow
unread "screen_until"

# gone_within and wait_gone: true of a process that ends, false of one that doesn't.
ended
kill -TERM "$BG"
gone_within 60000 "$BG" || fail "gone_within 60000 gave up on a process that ended (the wall clock stepped forwards)"
ended
kill -TERM "$BG"
wait_gone 60 "$BG" || fail "wait_gone 60 gave up on a process that ended (the wall clock stepped forwards)"
deaf
quick
t0=$(mono_ms)
if gone_within 5000 "$BG"; then fail "gone_within 5000 was true of a process that hasn't ended"; fi
gave_up "gone_within 5000" 5000 "$t0"
t0=$(mono_ms)
if wait_gone 5 "$BG"; then fail "wait_gone 5 was true of a process that hasn't ended"; fi
gave_up "wait_gone 5" 5000 "$t0"
slow
kill -KILL "$BG"
unread "gone_within and wait_gone"

# salsa_stop, vnc_stop and rdp_stop: true once what they stop ends at their TERM, false when it
# doesn't within their limit (salsa_stop kills it then).
SALSA_STATE=$W/state
mkdir -p "$SALSA_STATE"
: >"$SALSA_STATE/stderr"
ended
SALSA_PID=$BG
salsa_stop || fail "salsa_stop gave up on a server that ended 0.2 s after its TERM (the wall clock stepped forwards)"
ended
V_PID=$BG
vnc_stop V || fail "vnc_stop gave up on a testenv that ended 0.2 s after its TERM (the wall clock stepped forwards)"
ended
R_PID=$BG
rdp_stop R || fail "rdp_stop gave up on a testenv that ended 0.2 s after its TERM (the wall clock stepped forwards)"
deaf
quick
SALSA_PID=$BG
t0=$(mono_ms)
if salsa_stop 2>/dev/null; then fail "salsa_stop was true of a server that ignored its TERM"; fi
gave_up "salsa_stop" 2000 "$t0"
! alive "$BG" || fail "salsa_stop left a server that ignored its TERM running"
slow
deaf
quick
V_PID=$BG
t0=$(mono_ms)
if vnc_stop V; then fail "vnc_stop was true of a testenv that ignored its TERM"; fi
gave_up "vnc_stop" 10000 "$t0"
kill -KILL "$BG"
slow
deaf
quick
R_PID=$BG
t0=$(mono_ms)
if rdp_stop R; then fail "rdp_stop was true of a testenv that ignored its TERM"; fi
gave_up "rdp_stop" 10000 "$t0"
kill -KILL "$BG"
slow
unread "salsa_stop, vnc_stop and rdp_stop"

echo "ok: until_ok, screen_until, gone_within, wait_gone, salsa_stop, vnc_stop and rdp_stop keep their limits on the machine's clock while the wall clock steps"
