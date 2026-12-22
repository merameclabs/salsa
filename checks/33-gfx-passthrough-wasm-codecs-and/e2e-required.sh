#!/usr/bin/env bash
# Gate 33: the named Playwright tests exist. They run in gate 00's e2e check, three times; the
# @pt-perf ones also run alone, with their numbers, in this gate's `pt` measure.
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
P=desktop-passthrough.spec.ts
want $P "an rdp desktop opens over passthrough and is the X screen exactly"
# The canvas the page shows, not only the composite.
want $P "the passthrough canvas shows every present, and again after a reopen"
want $P "Progressive over passthrough equals salsa frame's picture"
want $P "the compositor equals salsa frame frame by frame on the fixtures"
# A resume within the replay bound continues over passthrough.
want $P "a passthrough primary that resumes without its picture continues over V"
want $P "a viewer who joins a passthrough session gets V while the primary keeps passthrough"
# A lean session lingers for its opener's resume instead of ending at a drop.
want $P "a lean session runs passthrough alone, refuses a join and ends when its primary closes it"
Q=desktop-passthrough-perf.spec.ts
want $Q "passthrough first frame and key-to-present @pt-perf"
want $Q "passthrough client cost on a 1080p Progressive office stream @pt-perf"
# The earlier tests that keep testing V, with ?egress=v, by their unchanged names.
want desktop-rdp.spec.ts "an rdp desktop opens over V and takes typing as scancodes"
want desktop-rdp.spec.ts "an rdp desktop that sends Progressive shows over V and takes typing"
want desktop-rdp.spec.ts "a dropped connection resumes an rdp session from a key frame"
want desktop-rdp-perf.spec.ts "RDP first frame and key-to-present over V @rdp-perf"
echo ok
