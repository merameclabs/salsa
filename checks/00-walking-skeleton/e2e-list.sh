#!/usr/bin/env bash
# The e2e suite's list of tests, as `npm --prefix web run e2e -- --list` prints it, on stdout. Every
# gate's `e2e.required` line (its own e2e-required.sh) greps it for the gate's titles.
#
# Listing loads every spec file of the suite: 2 s alone, 14 to 35 s in a check run at a load near
# 10, and a change to web/ runs some 40 of those lines. So a check run lists once: the first line
# that needs the list makes $GATE_RUN_DIR/e2e-list.txt, under a lock, and the others wait for it
# and read it, as the `tests.required` lines read the run's rust-tests.json. `tools/checks/line
# --plan`, whose lines each have a run directory of their own, names one file for all of them in
# GATE_E2E_LIST. The list is a function of web/tests/**, web/playwright.config.ts and Playwright's
# version, which nothing in a check run changes. A list that fails is not kept (the next line to
# need it lists again, and fails or not on its own), and Playwright's output is on stderr, in the
# line's log. With neither GATE_E2E_LIST nor a run directory (the script run by hand), it lists
# for itself, as each line always did.
set -euo pipefail
root=${REPO_ROOT:-$(cd "$(dirname "$0")/../.." && pwd)}
list() { npm --prefix "$root/web" run --silent e2e -- --list; }
file=${GATE_E2E_LIST:-}
if [[ -z $file && -n ${GATE_RUN_DIR:-} && -d $GATE_RUN_DIR ]]; then
  file=$GATE_RUN_DIR/e2e-list.txt
fi
if [[ -z $file ]]; then
  list
  exit
fi
# up: the machine's clock in hundredths of a second (/proc/uptime: gate 00's mono_ms says why).
up() {
  local s
  read -r s _ </proc/uptime
  echo $((${s%.*} * 100 + 10#${s#*.}))
}
exec 9>>"$file.lock"
asked=$(up)
flock 9
# A line that waited for another's list says so in its log: its seconds are that list's, not its own.
waited=$(($(up) - asked))
if [[ -e $file ]] && ((waited >= 100)); then
  echo "waited $((waited / 100)).$((waited % 100 / 10)) s for the run's e2e list, which another line was making" >&2
fi
if [[ ! -e $file ]]; then
  rc=0
  list >"$file.new" || rc=$?
  if ((rc != 0)); then
    rm -f "$file.new"
    exit "$rc"
  fi
  mv "$file.new" "$file"
fi
cat "$file"
