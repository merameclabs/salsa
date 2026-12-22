#!/usr/bin/env bash
# The verification harness (tools/harness): its browser's commands, headless, against a page this
# test serves with a self-signed certificate and Salsa's kind of CSP. `web` too: it reads the e2e
# suite's AXE_TAGS (web/tests/e2e/app-helpers.ts) and drives web/node_modules' Playwright and axe-core.
# areas: harness
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"

check browser --timeout 120 -- node "$REPO_ROOT/tools/harness/test-browser.mjs"
# agent-run, the fake-provider run it starts (tools/harness/README.md), against a stand-in
# for the --dev server's API: the vendor, the provider replaced, the run, a failure's clean-up; api,
# a call as a person, on the same stand-in (test_api.py); desk's mouse commands' xdotool calls, and
# the keyboard focus `type`, `key` and `video` look after on an Xvfb with xterms (test_desk.py, about 2 s).
# Six at a time, each in a worker process (tools/checks/unittest_jobs.py): one at a time, the tests
# took 15 s, most of it in the processes they start, and each test's servers, HOME and display are its own.
# Six, not four, on the machine's 7 cores: the suite is
# CPU (22 s of it for 88 tests), and four took 9.4 s beside five busy cores, six 7.5 to 8.2 s.
check agent-run.unit --timeout 120 -- python3 -I "$REPO_ROOT/tools/checks/unittest_jobs.py" --jobs 6 "$REPO_ROOT/tools/harness" 'test_*.py'
# unittest_jobs.py itself: tests side by side in processes of their own, failures said as unittest
# says them, and a module that doesn't import, no tests or a worker that dies failing the run.
check unittest-jobs --timeout 60 -- python3 -I -m unittest discover -s "$REPO_ROOT/tools/checks" -p 'test_unittest_jobs.py'
# link, the slow link it puts between the browser and a server (tools/harness/README.md, "A
# slow link"): its rates within 20% both ways, its delay, a live `set`, a refusal, a `stop` that
# leaves nothing, and the README's example in the order that shows the rate follow (link_test.py, about 6 s).
check link --timeout 60 -- python3 -I -m unittest discover -s "$REPO_ROOT/tools/harness" -p 'link_test.py'
# The justfile's recipes that pass arguments on (`just e2e FILE -g 'a name with spaces'`) pass each
# as the word it was, and `just bundle-size` builds into a directory of its own (justfile_args.py).
check justfile.args --timeout 60 -- python3 -I "$REPO_ROOT/checks/harness/justfile_args.py"
