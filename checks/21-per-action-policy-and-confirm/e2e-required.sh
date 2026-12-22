#!/usr/bin/env bash
# Gate 21: the named Playwright tests exist in confirm.spec.ts. They run in gate 00's e2e
# check.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
list=$(bash "${REPO_ROOT:-.}/checks/00-walking-skeleton/e2e-list.sh") || fail "playwright --list failed"
for t in "a held action is confirmed from the page" \
  "the confirm view declines an action" \
  "an agent's text is shown as text"; do
  lines=$(grep -F -- "$t" <<<"$list" || true)
  [[ $lines == *confirm.spec.ts* ]] || fail "no Playwright test titled '$t' in confirm.spec.ts"
done
echo ok
