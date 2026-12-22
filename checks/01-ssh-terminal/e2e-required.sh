#!/usr/bin/env bash
# Gate 01: the gate's named Playwright tests exist. They run in gate 00's e2e check.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
list=$(bash "${REPO_ROOT:-.}/checks/00-walking-skeleton/e2e-list.sh") || fail "playwright --list failed"
for t in "lists the configured targets" "runs a command and shows its output" \
  "resizes the remote pty" "shows the exit status when the shell exits" \
  "reports a host key mismatch"; do
  grep -qF "$t" <<<"$list" || fail "no Playwright test titled '$t'"
done
echo ok
