#!/usr/bin/env bash
# Gate 03: the gate's named Playwright tests exist. They run in gate 00's e2e check.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
list=$(bash "${REPO_ROOT:-.}/checks/00-walking-skeleton/e2e-list.sh") || fail "playwright --list failed"
for t in "clicks reach a program in mouse mode" "shift-drag selects locally in mouse mode" \
  "wheel sends arrow keys on the alternate screen" \
  "focus changes reach a program that asks for them" \
  "key releases reach a program in kitty mode" "a blocked side effect shows a notice" \
  "an allowed clipboard write reaches the clipboard" \
  "queries see the browser's theme and cell size" \
  "vttest screens match the gateway in the browser"; do
  grep -qF "$t" <<<"$list" || fail "no Playwright test titled '$t'"
done
echo ok
