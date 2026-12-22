#!/usr/bin/env bash
# areas: gate-05 gate-24
# (clock.sh holds wait_for and probe_done, which are gate 05's and gate 24's: a change to either
# lib runs it. checks/clock/ holds the other helpers that wait or stop, and the readings of the
# wall clock that stay.)
# What the machine does to a check, and what the checks' tooling does about it.
# - Where the checks' scratch is (tools/checks/gate-line.sh says why): in RAM, a failed line's kept
#   on the disk.
# - tools/vm-pauses, which records the host's whole-VM pauses beside every check run's logs (and
#   gate-line.sh and e2e.sh, which start it and name a pause in a failed check's log), and a stall
#   of part of the machine: a new process that waits for a CPU while the recorder ticks on time,
#   and a task that waits in the kernel, unable to run (most often for the disk).
# - What `just e2e` keeps (tools/e2e-run): each run in a directory of its own that the
#   next doesn't touch, its pauses, and each failed try named beside the pauses that overlapped it.
# - Which clock the helpers that wait or stop measure a deadline or a limit on (gate 00's mono_ms
#   says why): the machine's own, which a pause of the VM and the step of the wall clock after it
#   don't move (the stand-ins that show it, in clock-lib.sh, are checks/clock/'s too).
# - What tools/checks/e2e.sh promises of a run: the run's release build, and the whole suite for a
#   change to `core`. And which tests a change's `e2e.changed` runs: the spec files it edits, and
#   the tests of the others that pin what it changes (e2e_pins.py's rules, test_e2e_pins.py). And
#   which deep gate lines it runs before it merges, their scripts pinning what it alters
#   (deep_pins.py's rules, test_deep_pins.py).
# - Which gates a change to a gate's lib runs (tools/checks/discover.py's uses()): every gate that
#   runs its scripts, through other libs too.
# - That the Rust tests are built and listed once a run (gate 00's `tests.list`), and that a
#   gate's `tests.required` reads that list and takes no cargo lock; that the list is kept between
#   runs by what cargo read (tools/checks/rust-tests-cache), and built again when any of it changes.
# - That the e2e suite is listed once a run (gate 00's e2e-list.sh, under a lock, by the first
#   line that needs it), and that each gate's `e2e.required` reads that list.
# - That the web unit tests run once a run (gate 00's `web.unit.junit`), and that `web.unit` and
#   each gate's `web.unit-required` read their report and run no test.
# - That one Rust test that hangs is ended and fails by its name (.config/nextest.toml): nothing
#   else ends a single test, and `00.rust.test` would hold the machine to its own timeout.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"

check ram --timeout 60 -- bash "$C/ram.sh"
check gate-line --timeout 120 -- bash "$C/gate-line.sh"
check vm-pauses --timeout 60 -- bash "$C/vm-pauses.sh"
check vm-pauses.stall --timeout 60 -- bash "$C/vm-pauses-stall.sh"
check vm-pauses.blocked --timeout 60 -- bash "$C/vm-pauses-blocked.sh"
check e2e-check --timeout 60 -- bash "$C/e2e-check.sh"
check e2e-run --timeout 60 -- bash "$C/e2e-run.sh"
check clock --timeout 120 -- bash "$C/clock.sh"
check tests-list --timeout 60 -- bash "$C/tests-list.sh"
check e2e-list --timeout 60 -- bash "$C/e2e-list.sh"
check web-unit-report --timeout 120 -- bash "$C/web-unit-report.sh"
check test-hang --timeout 120 -- bash "$C/test-hang.sh"
check discover --timeout 60 -- python3 -m unittest discover -s "$REPO_ROOT/tools/checks" -p 'test_discover.py'
check e2e-pins --timeout 60 -- python3 -m unittest discover -s "$REPO_ROOT/tools/checks" -p 'test_e2e_pins.py'
check deep-pins --timeout 60 -- python3 -m unittest discover -s "$REPO_ROOT/tools/checks" -p 'test_deep_pins.py'
