#!/usr/bin/env bash
# Gate 54: the named Playwright tests exist. They run in gate 00's e2e check, three times. The
# gallery's baselines are committed: gate 53's e2e-required.sh checks that.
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
want app-admin.spec.ts "an admin adds an ssh, a vnc and an rdp target in the app, and each opens @app"
want app-admin.spec.ts "a user of the role the admin grants finds the new target and opens it @app"
want app-admin.spec.ts "an edit made since the page loaded is refused, and Reload shows it @app"
want app-admin.spec.ts "a target is duplicated with its secret's binding shown, and deleted from the list @app"
want app-admin.spec.ts "the server's validation errors are named at their fields and in the summary @app"
want app-admin.spec.ts "someone who isn't an admin sees no Connections, and the admin routes refuse them @app"
want app-admin.spec.ts "every request the admin's walk makes is an operation of api/openapi.json @app"
want app-admin-keyboard.spec.ts "an admin adds a target and deletes it with the keyboard alone, at a tablet's width @app"
want app-admin-a11y.spec.ts "no axe violation on the admin's routes and dialogs, in either theme @app"
want app-gallery.spec.ts "the gallery's form, table and dialog are complete from the keyboard @app"
echo ok
