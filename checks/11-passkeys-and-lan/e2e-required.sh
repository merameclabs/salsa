#!/usr/bin/env bash
# Gate 11: the named Playwright tests exist, in web/tests/e2e/passkeys.spec.ts. They run in
# gate 00's e2e check, three times over.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
list=$(bash "${REPO_ROOT:-.}/checks/00-walking-skeleton/e2e-list.sh") || fail "playwright --list failed"
for t in "registers a passkey and signs in with it alone" \
  "lists passkeys and removes one, which then can't sign in" \
  "a passkey sign-in can't be replayed" \
  "another user can't remove someone's passkey" \
  "dev mode offers no passkeys"; do
  lines=$(grep -F -- "$t" <<<"$list" || true)
  [[ $lines == *passkeys.spec.ts* ]] || fail "no Playwright test titled '$t' in passkeys.spec.ts"
done
echo ok
