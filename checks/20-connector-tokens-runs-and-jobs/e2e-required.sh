#!/usr/bin/env bash
# Gate 20: the named Playwright tests exist in connectors.spec.ts. They run in gate 00's
# e2e check.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
list=$(bash "${REPO_ROOT:-.}/checks/00-walking-skeleton/e2e-list.sh") || fail "playwright --list failed"
for t in "a connector token is shown once and works at /mcp" \
  "revoking a connector token ends it" \
  "consent can narrow an app's targets"; do
  lines=$(grep -F -- "$t" <<<"$list" || true)
  [[ $lines == *connectors.spec.ts* ]] || fail "no Playwright test titled '$t' in connectors.spec.ts"
done
echo ok
