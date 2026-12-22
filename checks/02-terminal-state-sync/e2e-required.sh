#!/usr/bin/env bash
# Gate 02: the gate's named Playwright tests exist. They run in gate 00's e2e check.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
list=$(bash "${REPO_ROOT:-.}/checks/00-walking-skeleton/e2e-list.sh") || fail "playwright --list failed"
for t in "second viewer sees the same screen" \
  "resumes after a dropped connection without duplicating output" "ctrl-c stops a flood" \
  "browser screen matches the gateway snapshot" "viewer input is ignored" \
  "measures main-thread long tasks during a flood @perf"; do
  grep -qF "$t" <<<"$list" || fail "no Playwright test titled '$t'"
done
echo ok
