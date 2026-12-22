#!/usr/bin/env bash
# Gate 56: the named Playwright tests exist. They run in gate 00's e2e check, three times.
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
want app-first-run.spec.ts "a new server is set up from the browser: the first admin with a passkey, who then sees the checklist @app"
want app-first-run.spec.ts "the first-run code works once, a wrong one is refused at its field, and sign-in offers only passkeys @app"
want app-passkeys.spec.ts "a person adds a passkey in Preferences, signs in with it, and removes it @app"
want app-users.spec.ts "an admin gives a user a role, turns them off, which ends their session and sign-in, and turns them on @app"
want app-users.spec.ts "an admin can't turn off their own account or take away their own admin role @app"
want app-users.spec.ts "someone who isn't an admin sees no Users, and the users and roles routes refuse them @app"
want app-users.spec.ts "every request the people admin's walk makes is an operation of api/openapi.json or a sign-in route @app"
want app-users-keyboard.spec.ts "an admin finds a user and saves their roles with the keyboard alone, at a tablet's width @app"
want app-users-a11y.spec.ts "no axe violation in first run, sign-in, the passkeys section, users, a user and roles, in either theme @app"
echo ok
