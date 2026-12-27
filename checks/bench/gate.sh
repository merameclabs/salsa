#!/usr/bin/env bash
# The benchmark beside Apache Guacamole (bench/, its README): the tests of its pure halves. No
# namespace, no server and no browser: `bench/run smoke` is the benchmark's own try of those, on
# a machine with the bench dev shell.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"

# The link's profiles and the tc commands each comes to, the counters' reading and the
# self-test's verdict (test_link.py); every configuration file and script `bench/run up` writes,
# each product's connections from settings.toml, Guacamole's files the same in both modes, the
# measures' plan and the motion scene's frames (test_configs.py); the results' statistics, the
# rule that says who leads, and the tables (test_report.py); a scene's stop (test_run.py).
check unit --timeout 60 -- python3 -I -m unittest discover -s "$REPO_ROOT/bench" -p 'test_*.py'
# The reading of pictures, on pictures the test draws (frames.test.mjs), and the browser's
# arguments (rig.test.mjs, which loads Playwright from web/node_modules and starts no browser).
check frames --timeout 60 -- node --test "$REPO_ROOT/bench/frames.test.mjs" "$REPO_ROOT/bench/rig.test.mjs"
# The benchmark's numbers in README.md (once it has the block) and docs/reports/bench.md are what
# bench/results/latest.json renders, and that file's rows are those of its own samples.
check report --timeout 60 -- python3 -I "$REPO_ROOT/bench/report.py" check
