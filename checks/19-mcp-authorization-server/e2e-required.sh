#!/usr/bin/env bash
# Gate 19: the named Playwright tests exist in oauth.spec.ts. They run in gate 00's e2e
# check.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
list=$(bash "${REPO_ROOT:-.}/checks/00-walking-skeleton/e2e-list.sh") || fail "playwright --list failed"
for t in "a consent request shows the app and returns a code after sign-in" \
  "denying a consent request returns access_denied" \
  "connected apps lists a grant and revokes it"; do
  lines=$(grep -F -- "$t" <<<"$list" || true)
  [[ $lines == *oauth.spec.ts* ]] || fail "no Playwright test titled '$t' in oauth.spec.ts"
done
echo ok
