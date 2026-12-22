#!/usr/bin/env bash
# Gate 32: the Playwright tests of the layout floor and of Connected apps following a consent exist
# where they belong. They run in gate 00's e2e check.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
list=$(bash "${REPO_ROOT:-.}/checks/00-walking-skeleton/e2e-list.sh") || fail "playwright --list failed"
need() {
  local file=$1 t=$2 lines
  lines=$(grep -F -- "$t" <<<"$list" || true)
  [[ $lines == *"$file"* ]] || fail "no Playwright test titled '$t' in $file"
}
need watch.spec.ts "a person's own terminal and desktop keep a usable size beside a full Agents box"
need oauth.spec.ts "connected apps follows a consent given in another tab"
echo ok
