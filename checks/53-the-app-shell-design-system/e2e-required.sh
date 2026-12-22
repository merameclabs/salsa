#!/usr/bin/env bash
# Gate 53: the named Playwright tests exist. They run in gate 00's e2e check, three times; the
# @app-perf one also runs alone in this gate's `measure app`.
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
want app-shell.spec.ts "every route of the app loads from its deep link, and an unknown path shows not found @app"
want app-shell.spec.ts "the user menu works from the keyboard, and the theme it sets is kept @app"
want app-shell.spec.ts "the app shows its loading and error states, and retries @app"
want app-sign-in.spec.ts "signing in with OIDC from a deep link returns to it, and signing out returns to sign-in @app"
want app-sign-in.spec.ts "a failed sign-in shows its reason in the app @app"
want app-home.spec.ts "home lists the user's targets by role, and the search filters them @app"
want app-session.spec.ts "a terminal opens in the app through the elements, and closes @app"
want app-session.spec.ts "a vnc desktop opens in the app, and takes the pointer and keys @app"
want app-session.spec.ts "the escape chord leaves the session for its toolbar @app"
want app-keyboard.spec.ts "the demo from the keyboard alone, in the dark theme, at a tablet's width @app"
want app-a11y.spec.ts "no axe violation on any route, in either theme @app"
want app-gallery.spec.ts "the gallery's screenshots in the light and dark themes @app"
want app-gallery.spec.ts "the gallery's button, field and menu are complete from the keyboard @app"
want app-contract.spec.ts "every request the app makes is an operation of api/openapi.json or a sign-in route, and the CSP holds @app"
want app-perf.spec.ts "the app's home and a terminal's first picture, from navigation and from a click @app-perf"
# The gallery's baselines are committed: toHaveScreenshot writes a missing one and fails, so an
# uncommitted baseline would pass the next run on this box alone.
snaps=web/tests/e2e/app-gallery.spec.ts-snapshots
n=$(git ls-files -- "$snaps/*.png" | wc -l)
((n >= 2)) || fail "$snaps holds $n committed screenshots, not the light and the dark one"
echo ok
