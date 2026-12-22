#!/usr/bin/env bash
# Gate 22: the named Playwright tests exist in agents.spec.ts. They run in gate 00's e2e
# check.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
list=$(bash "${REPO_ROOT:-.}/checks/00-walking-skeleton/e2e-list.sh") || fail "playwright --list failed"
for t in "an agent is killed and lifted from the page" \
  "a killed agent's confirmation is withdrawn"; do
  lines=$(grep -F -- "$t" <<<"$list" || true)
  [[ $lines == *agents.spec.ts* ]] || fail "no Playwright test titled '$t' in agents.spec.ts"
done
echo ok
