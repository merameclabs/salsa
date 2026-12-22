#!/usr/bin/env bash
# Gate 16: the named Playwright tests exist in recordings.spec.ts. They run in gate 00's e2e check.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
list=$(bash "${REPO_ROOT:-.}/checks/00-walking-skeleton/e2e-list.sh") || fail "playwright --list failed"
for t in "a closed session is listed and plays back" \
  "seeking shows the screen at that moment" \
  "a live session is listed as live" \
  "a tampered recording shows an error and doesn't play" \
  "input pauses while the recording is behind, and the page says so"; do
  lines=$(grep -F -- "$t" <<<"$list" || true)
  [[ $lines == *recordings.spec.ts* ]] || fail "no Playwright test titled '$t' in recordings.spec.ts"
done
echo ok
