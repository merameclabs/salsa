#!/usr/bin/env bash
# Gate 15: the named Playwright tests exist in auth-prompts.spec.ts. They run in gate 00's e2e
# check.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
list=$(bash "${REPO_ROOT:-.}/checks/00-walking-skeleton/e2e-list.sh") || fail "playwright --list failed"
for t in "keyboard-interactive prompts show in a dialog with their echo flags, and the answers open the session" \
  "each round of prompts gets its own answers" \
  "a wrong answer fails the session with auth_failed" \
  "an unanswered prompt times out with auth_timeout" \
  "cancelling a prompt closes the session" \
  "prompt text is shown as plain text" \
  "a vaulted password logs in with no prompt and never reaches the page"; do
  lines=$(grep -F -- "$t" <<<"$list" || true)
  [[ $lines == *auth-prompts.spec.ts* ]] || fail "no Playwright test titled '$t' in auth-prompts.spec.ts"
done
echo ok
