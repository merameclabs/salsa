#!/usr/bin/env bash
# Gate 12: the named Playwright tests exist in tickets.spec.ts. They run in gate 00's e2e check.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
list=$(bash "${REPO_ROOT:-.}/checks/00-walking-skeleton/e2e-list.sh") || fail "playwright --list failed"
for t in "the page connects only when it launches, with a ticket from a one-time code" \
  "the proof-of-possession key can't be exported" \
  "a dropped connection resumes with a fresh ticket and the same key" \
  "a join link joins with a ticket of its own" \
  "a page whose sign-in ended can't launch"; do
  lines=$(grep -F -- "$t" <<<"$list" || true)
  [[ $lines == *tickets.spec.ts* ]] || fail "no Playwright test titled '$t' in tickets.spec.ts"
done
echo ok
