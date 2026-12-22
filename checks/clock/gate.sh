#!/usr/bin/env bash
# Which clock the checks measure a deadline, a limit or a duration of the machine's work on: the
# machine's own (gate 00's mono_ms says why), which a pause of the VM and the step of the wall clock
# after it don't move. scratch.clock holds wait_for, probe_done and ms_since.
# areas: gate-scratch
# (stops.sh uses checks/scratch/clock-lib.sh. wall-clock.py reads every check's scripts: its areas
# are in tools/checks/gates.toml.)
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"

# The helpers that wait or stop with a limit keep it on the machine's clock while the wall clock
# steps: until_ok, screen_until, gone_within, wait_gone, salsa_stop, vnc_stop and rdp_stop.
check stops --timeout 120 -- bash "$C/stops.sh"
# Every reading of the wall clock in a check's scripts says why it is the wall clock.
check wall-clock --timeout 60 -- python3 -I "$C/wall-clock.py"
# Its own tests: what it takes for a reading of the wall clock, and the reason it wants.
check unit --timeout 60 -- python3 -I -m unittest discover -s "$C" -p 'test_*.py'
# The work clock (work-clock.sh) a check's deadline counts a stop of the whole VM on, which the
# machine's clock counts: a stop of its ticker left out, read while it lasts and after, work_wait's
# deadline held past one, a shorter stop left out at a finer grain, and the ticker ending with its
# shell.
check work --timeout 60 -- bash "$C/work-clock-test.sh"
