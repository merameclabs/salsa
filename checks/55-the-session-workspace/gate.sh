#!/usr/bin/env bash
# Gate 55: The session workspace. Run with `just gate`. Line types:
# tools/checks/gatelib.sh.
# - Gate 00 builds and tests everything, and runs the whole e2e suite three times: the
#   workspace's tests (app-workspace*.spec.ts, app-session-controls.spec.ts, app-preferences.spec.ts)
#   and the gallery's new keyboard test among the rest, and the old page's suite unchanged.
# - Gate 06's openapi.valid and openapi.live check the two preferences operations with the rest, and
#   reach every status they document; gate 53's api.conventions holds them to the conventions,
#   api.generated the generated client, app.rules the product rules and its bundle budgets the
#   app's size (the workspace loads lazily); gate 52's api.reports the packages' reports.
# - This gate checks the preferences API black-box (whose, ETags, rules, a new sign-in and a restart,
#   the schema's corpus) and the packages' new public surface in their reports.
# - No measure of its own: a tab switch draws from the canvas it has, and gate 53's app and bundle
#   measures and gate 52's embed and bundle measures hold the paths it touches.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test, web.unit
# and e2e checks.
check tests.required -- bash "$C0/require-rust-tests.sh" \
  preferences_answer_the_defaults_until_written preferences_writes_take_an_etag_and_never_lose_an_update \
  each_preferences_rule_is_refused_at_its_pointer preferences_belong_to_their_caller \
  the_store_upgrades_to_15_with_preferences
check web.unit-required -- bash "$C/web-unit-required.sh"
check e2e.required -- bash "$C/e2e-required.sh"

# Preferences kept by the server, black-box, in login mode and in --dev: each principal's own; a
# write's Sec-Fetch-Site; the defaults and their tag; ETags and preconditions; the body's limit and
# rules at their pointers; a new sign-in and a restart; the schema's corpus judged alike by the
# document and the server; @salsa/api's PreferencesSchema.
check prefs.api --timeout 600 -- bash "$C/prefs.sh"

# The packages' public surface for the workspace: each member in its API report, and the attributes
# the elements observe.
check elements.surface -- python3 -I "$C/surface.py"
