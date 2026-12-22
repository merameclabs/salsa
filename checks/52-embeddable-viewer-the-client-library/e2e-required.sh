#!/usr/bin/env bash
# Gate 52: the named Playwright tests exist. They run in gate 00's e2e check, three times; the
# @embed-perf one also runs alone in this gate's `measure embed`.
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
want embed.spec.ts "a page on another origin shows a terminal through the packages, with a ticket from its backend @embed"
want embed.spec.ts "a page on another origin shows a vnc desktop, and its pointer and keys reach the desktop @embed"
want embed.spec.ts "the elements' attributes, events and methods @embed"
want embed.spec.ts "the elements add nothing to the host page: no style, no global, and workers from the assets base @embed"
want embed.spec.ts "a host page's strict CSP and Trusted Types hold with the elements @embed"
want embed.spec.ts "an embedded session that the backend's ticket can't open reports its error @embed"
want embed-perf.spec.ts "embedded terminals' and desktops' first picture, from connect @embed-perf"
echo ok
