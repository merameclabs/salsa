#!/usr/bin/env bash
# Gate 46: the named Playwright tests exist in live-view.spec.ts and live-view-perf.spec.ts.
# They run in gate 00's e2e check (three times); the perf test also runs in this gate's measure.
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
want live-view.spec.ts "an MCP Apps host shows an agent's desktop live, and Pause stops the agent"
want live-view.spec.ts "Take over opens Salsa's page, and the live view is hidden until the hand-back"
want live-view.spec.ts "request_human shows the request in the host and in Salsa's page, and the agent hears lease_returned"
want live-view.spec.ts "the live view falls back to stills without WebCodecs"
want live-view-perf.spec.ts "live view first picture and frame rate @live-view-perf"
echo ok
