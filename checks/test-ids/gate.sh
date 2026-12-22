#!/usr/bin/env bash
# The test ids the web tests look for are the web code's (checks/README.md).
# The e2e suite and the demo walk run whole only on main, so a test id renamed in the app broke the
# spec files nobody edited there, a day later. This finds it before the merge: any change under
# web/ runs it, in a second.
# areas: web
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"

# Every getByTestId and [data-testid…] of web/tests is an id a source under web/ has or builds.
check known -- python3 -I "$C/test-ids.py"

# The check's own tests: a renamed id or prefix fails, an id built from a template or a component's
# prop is there, a one-part template makes none.
check unit --timeout 60 -- python3 -I -m unittest discover -s "$C" -p 'test_*.py'
