#!/usr/bin/env bash
# Gate 31: the named Playwright tests exist in watch.spec.ts. They run in gate 00's e2e check (three
# times).
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
list=$(bash "${REPO_ROOT:-.}/checks/00-walking-skeleton/e2e-list.sh") || fail "playwright --list failed"
for t in "a person watches an agent's desktop, takes over and hands it back" \
  "a person watches an agent's terminal job, takes over and hands it back" \
  "a watcher sees where the agent's pointer is" \
  "another user sees and controls none of an agent's sessions"; do
  lines=$(grep -F -- "$t" <<<"$list" || true)
  [[ $lines == *watch.spec.ts* ]] || fail "no Playwright test titled '$t' in watch.spec.ts"
done
echo ok
