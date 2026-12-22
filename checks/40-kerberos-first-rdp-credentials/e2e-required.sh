#!/usr/bin/env bash
# Gate 40: the named Playwright tests exist, in desktop-kerberos.spec.ts (a Kerberos vault
# target and a prompt target through the dev KDC proxy). Gate 00's e2e check runs them three times.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
list=$(bash "${REPO_ROOT:-.}/checks/00-walking-skeleton/e2e-list.sh") || fail "playwright --list failed"
want() { # FILE TITLE
  local lines
  lines=$(grep -F -- "$2" <<<"$list" || true)
  [[ $lines == *"$1"* ]] || fail "no Playwright test titled '$2' in $1"
}
for t in "a kerberos rdp target opens in the browser, and its login is kerberos" \
  "a target that asks shows the sign-in dialog and opens with the person's own account" \
  "a wrong password at the sign-in dialog ends the open with auth_failed"; do
  want desktop-kerberos.spec.ts "$t"
done
# The file runs against the dev shell's realm, not against NTLM: it, or the helpers it uses, start
# testenv kdc and testenv rdp --kerberos.
f=web/tests/e2e/desktop-kerberos.spec.ts
[[ -f $f ]] || fail "$f is missing"
both=$(cat "$f" web/tests/e2e/desktop-helpers.ts)
grep -q "'kdc'" <<<"$both" || fail "neither $f nor desktop-helpers.ts starts testenv kdc"
grep -q -- "'--kerberos'" <<<"$both" || fail "neither $f nor desktop-helpers.ts starts testenv rdp with --kerberos"
echo ok
