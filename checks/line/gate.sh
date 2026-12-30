#!/usr/bin/env bash
# tools/checks/line, which runs and times named gate lines as `just gate` runs them (old against
# new with --at): its tests, in a repository of their own with the real gate-line.sh, gatelib.sh and
# vm-pauses. Its area (`line`) has the tool, its tests and what it calls. The tests run four at a
# time (each has a repository and processes of its own): one at a time, they took 14 to 22 s on a
# busy machine, over the ceiling of a check before a merge.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"

check unit --timeout 120 -- python3 -I "$REPO_ROOT/tools/checks/test_line.py" --jobs 4
# tools/checks/passes, which lists a check's last passes and what ran beside each, for a check
# that is over its ceiling: its tests, on a results.jsonl and run directories of their own.
check passes --timeout 60 -- python3 -I -m unittest discover -s "$REPO_ROOT/tools/checks" -p test_passes.py
# tools/checks/run, which is `just gate`: its tests, in a repository of their own with a
# discover.py and an area map of their own.
check run --timeout 60 -- python3 -I -m unittest discover -s "$REPO_ROOT/tools/checks" -p test_run.py
# tools/checks/scratch.py (where `just gate` and `just test` keep their temporary files): its tests.
check scratch --timeout 60 -- python3 -I -m unittest discover -s "$REPO_ROOT/tools/checks" -p test_scratch.py
# tools/checks/advisories (cargo deny, its findings a line each): its tests, on stand-ins for deny.sh that print what cargo deny printed.
check advisories --timeout 60 -- python3 -I -m unittest discover -s "$REPO_ROOT/tools/checks" -p test_advisories.py
# tools/checks/e2e-room (the whole browser suite against its timeout): its tests, in a repository of their own with a results.jsonl,
# an e2e log and a discover.py of their own.
check e2e-room --timeout 60 -- python3 -I -m unittest discover -s "$REPO_ROOT/tools/checks" -p test_e2e_room.py
# tools/checks/recorded_commit.py (a commit that a record names is in the history, or is one that
# checks/pre-publication-commits.txt lists): its tests, in a repository of their own, and the list's lines.
check recorded-commit --timeout 60 -- python3 -I -m unittest discover -s "$REPO_ROOT/tools/checks" -p test_recorded_commit.py
