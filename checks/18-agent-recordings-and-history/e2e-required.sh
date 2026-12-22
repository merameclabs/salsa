#!/usr/bin/env bash
# Gate 18: the named Playwright tests exist in history.spec.ts. They run in gate 00's e2e check.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
list=$(bash "${REPO_ROOT:-.}/checks/00-walking-skeleton/e2e-list.sh") || fail "playwright --list failed"
for t in "a gap marker opens the lines it skipped" \
  "an ended session's gap marker points to its recording" \
  "an agent session's recording plays as a transcript"; do
  lines=$(grep -F -- "$t" <<<"$list" || true)
  [[ $lines == *history.spec.ts* ]] || fail "no Playwright test titled '$t' in history.spec.ts"
done
echo ok
