#!/usr/bin/env bash
# Gate 45: the named Playwright tests exist in desktop-watch.spec.ts. They run in gate 00's
# e2e check (three times).
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
list=$(bash "${REPO_ROOT:-.}/checks/00-walking-skeleton/e2e-list.sh") || fail "playwright --list failed"
for t in "a viewer who joins sees a still at once, then video, and the opener's stream doesn't restart" \
  "a viewer with ?egress=stills sees the desktop as stills" \
  "the opener sees who is watching, and a banner when someone joins"; do
  lines=$(grep -F -- "$t" <<<"$list" || true)
  [[ $lines == *desktop-watch.spec.ts* ]] || fail "no Playwright test titled '$t' in desktop-watch.spec.ts"
done
echo ok
