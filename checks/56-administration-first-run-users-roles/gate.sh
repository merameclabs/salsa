#!/usr/bin/env bash
# Gate 56: Administration: first run, users and roles. Run with `just gate`.
# Line types: tools/checks/gatelib.sh.
# - Gate 00 builds and tests everything, and runs the whole e2e suite three times: first run
#   on servers of its own (app-first-run.spec.ts), passkeys in the app (app-passkeys.spec.ts), and
#   users and roles (app-users*.spec.ts), beside the old page's suite unchanged.
# - Gate 06's openapi.valid and openapi.live check the eight new operations with the rest and reach
#   their statuses (the passkeys' login-mode statuses are this gate's passkeys.api); gate 53's
#   api.conventions holds them to the conventions, api.generated the generated client, app.rules the
#   product rules with the seven sign-in routes, and its bundle budgets the app's size.
# - This gate checks first run, the passkey operations, users and roles, and every admin operation's
#   refusal to a non-admin black-box, and SWP's new close reason in the golden vectors.
# - No measure of its own: nothing here is on a path the plan's targets measure; gate 53's bundle
#   and app measures hold the app's size and its terminal from a click.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test, web.unit
# and e2e checks.
check tests.required -- bash "$C0/require-rust-tests.sh" \
  login_mode_starts_without_an_identity_provider login_mode_names_admin_the_admin_role_by_default \
  first_run_is_open_until_an_admin_exists_and_never_after_it_completes \
  the_first_run_code_is_checked_before_a_ceremony_starts the_first_run_makes_a_local_admin_in_one_transaction \
  the_store_upgrades_to_16_with_first_run_and_disabled_users passkeys_through_the_api_are_the_callers_own \
  a_local_users_last_passkey_cant_be_removed admin_user_edits_take_an_etag_and_grant_roles_by_email \
  an_admin_cant_turn_off_themselves_or_drop_their_own_admin_role \
  a_user_turned_off_has_no_roles_no_session_and_no_sign_in turning_a_user_off_ends_their_sessions_and_their_agents \
  the_roles_list_names_each_roles_people_agents_and_targets every_people_change_is_audited_as_its_caller
check web.unit-required -- bash "$C/web-unit-required.sh"
check e2e.required -- bash "$C/e2e-required.sh"

# Login mode without an identity provider, and first run, black-box: the stderr line and its code,
# /auth/methods, login_unavailable, /auth/setup/start's steps and options, a finish that doesn't
# verify, no code in a log or the store, closed by a CLI grant and after a restart, [admin]'s roles
# deciding it, and with Dex in [oidc].
check firstrun.api --timeout 600 -- bash "$C/firstrun.sh"

# A person's passkeys through the API, black-box: alice's list, the registration's options, the
# create's and delete's refusals at their pointers, the 600 s window, Sec-Fetch-Site, no-store,
# DPoP's 401 and --dev's browser's 403.
check passkeys.api --timeout 600 -- bash "$C/passkeys.sh"

# Users, roles and turning a user off, black-box: lists, reads and ETags; roles as the email's
# grants, audited as the admin; the self rule; a user turned off loses their cookie, their sign-in
# and their connector token, and comes back; the roles' list.
check people.api --timeout 600 -- bash "$C/people.sh"

# Every admin operation api/openapi.json names, read from the document, is 403 to a user and a
# service principal who aren't admins, and nothing is written.
check admin.refused --timeout 600 -- bash "$C/refused.sh"

# SWP's close reason `revoked` has a golden vector. Gate 00's vector tests decode it in Rust and in
# TypeScript.
check swp.revoked -- jq -e '[.cases[] | select(.kind == "message" and .channel == 0 and .error == null
  and .message.type == "Closed" and .message.reason == "revoked")] | length > 0' "$REPO_ROOT/testdata/swp/vectors.json"
