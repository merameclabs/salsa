#!/usr/bin/env bash
# Gate 10: the named Playwright tests exist. They run in gate 00's e2e check.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
list=$(bash "${REPO_ROOT:-.}/checks/00-walking-skeleton/e2e-list.sh") || fail "playwright --list failed"
for t in "signs in through the identity provider and opens a permitted target" \
  "shows each user only the targets their roles allow" \
  "signs out and back in" \
  "shows why a sign-in failed" \
  "a same-site page can't use the session" \
  "a cross-site page can't frame Salsa" \
  "trusted types block HTML injection, and the app raises no CSP violations" \
  "dev mode needs no sign-in"; do
  grep -qF "$t" <<<"$list" || fail "no Playwright test titled '$t'"
done
grep -q "identity.spec.ts" <<<"$list" || fail "no tests in web/tests/e2e/identity.spec.ts"
echo ok
