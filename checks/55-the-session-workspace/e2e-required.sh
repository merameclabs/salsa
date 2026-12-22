#!/usr/bin/env bash
# Gate 55: the named Playwright tests exist. They run in gate 00's e2e check, three times. The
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
want app-workspace.spec.ts "three sessions open at once in tabs, and each is still right after the others had the focus @app"
want app-workspace.spec.ts "a session stays open while the person goes home and back, and closing its tab closes it @app"
want app-workspace.spec.ts "a dropped connection shows as reconnecting in its tab and its bar, and the session comes back @app"
want app-workspace.spec.ts "a join link opens the session in a second window as a viewer, and the opener sees who watches @app"
want app-workspace.spec.ts "every request the workspace makes is an operation of api/openapi.json @app"
want app-session-controls.spec.ts "the session menu sends Ctrl+Alt+Del, Win and Alt+Tab to a desktop, and pastes the local clipboard @app"
want app-session-controls.spec.ts "text the browser won't write to the clipboard shows a toast whose button copies it @app"
want app-session-controls.spec.ts "a blocked paste and a blocked link show as notices @app"
want app-session-controls.spec.ts "keyboard-interactive prompts show in the app's dialog, and their answers open the session @app"
want app-session-controls.spec.ts "the details show the transport, the egress, the display, the keyboard and the sound, and Mute silences it @app"
want app-session-controls.spec.ts "screen-reader mode mirrors the terminal's rows and announces new output @app"
want app-session-controls.spec.ts "input paused while the recording is behind is said in the session @app"
want app-preferences.spec.ts "preferences are kept by the server across a new sign-in, and open sessions follow the escape chord @app"
want app-preferences.spec.ts "a stale save of the preferences is refused, and Reload shows the other change @app"
want app-workspace-keyboard.spec.ts "two sessions switched, the session menu used and the preferences saved with the keyboard alone, at a tablet's width @app"
want app-workspace-a11y.spec.ts "no axe violation in the workspace, its menu, details, dialogs and toasts, or the preferences, in either theme @app"
want app-gallery.spec.ts "the gallery's tabs and toasts are complete from the keyboard @app"
echo ok
