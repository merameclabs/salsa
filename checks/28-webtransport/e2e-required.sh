#!/usr/bin/env bash
# Gate 28: the named Playwright tests exist in transport.spec.ts and transport-perf.spec.ts. They
# run in gate 00's e2e check, three times.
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
for t in "a terminal opens over WebTransport and takes typing" \
  "with ?transport=wss the page stays on WSS" \
  "a vnc desktop opens over WebTransport, over V" \
  "with ?egress=rects a vnc desktop stays lossless over WebTransport" \
  "a dropped WebTransport connection resumes its session" \
  "a viewer on WSS joins a session opened over WebTransport" \
  "where UDP is dropped the page falls back to WSS"; do
  want transport.spec.ts "$t"
done
want transport-perf.spec.ts "the race's choice, the fallback's cost and a terminal's open over each transport @transport-perf"
echo ok
