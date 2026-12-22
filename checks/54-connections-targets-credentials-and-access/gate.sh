#!/usr/bin/env bash
# Gate 54: Connections: targets, credentials and access. Run with `just gate`. Line
# types: tools/checks/gatelib.sh.
# - Gate 00 builds and tests everything, and runs the whole e2e suite three times: the app's
#   admin tests (app-admin*.spec.ts) and the gallery's new keyboard test among the rest.
# - Gate 06's openapi.valid and openapi.live check the seven admin operations with the rest, and
#   reach every status they document; gate 53's api.conventions holds them to the conventions (edits
#   by If-Match and If-None-Match), api.session pins me's admin, and api.generated the generated client;
#   gate 23's sandbox.denials the keys process's right beneath keys/vault/.
# - This gate checks the admin API black-box (who is an admin, ETags, sources, secrets and their
#   hygiene, the audit), the server's checks against the published schema on a corpus, and the CLI and
#   the API agreeing.
# - No measure of its own: nothing here is on a path the plan's targets measure, and gate 53's bundle
#   budgets hold the app's size.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test, web.unit
# and e2e checks.
check tests.required -- bash "$C0/require-rust-tests.sh" \
  the_admin_roles_make_an_admin the_admin_operations_refuse_a_caller_who_isnt_an_admin \
  a_target_settings_document_round_trips_for_every_kind each_settings_rule_is_refused_at_its_pointer \
  the_cli_and_the_api_check_a_target_alike target_edits_take_an_etag_and_never_lose_an_update \
  config_and_sandbox_targets_are_not_the_admin_apis the_keys_process_writes_the_vault_under_a_precondition \
  no_secret_value_leaves_the_vault admin_lists_page_with_a_cursor every_admin_write_is_audited_as_its_caller
check web.unit-required -- bash "$C/web-unit-required.sh"
check e2e.required -- bash "$C/e2e-required.sh"

# The admin API, black-box, in login mode and in --dev: who is an admin and me's admin; every
# operation refused to a user and a service principal without the role; an edit's Sec-Fetch-Site;
# ETags and preconditions; a CLI target edited; config targets read-only and sandbox targets absent;
# secrets written by the keys process, never answered, rebound only with their value; the audit's
# actors; no value in an answer, a log or salsa.db.
check admin.api --timeout 600 -- bash "$C/admin.sh"

# The server's checks agree with the published schema: a corpus of TargetSettings and SecretWrite
# bodies judged by api/openapi.json and by the server; the server-only rules at their pointers;
# documents read back normalized; @salsa/api's TargetSettingsSchema is the document's.
check admin.schema --timeout 600 -- bash "$C/schema.sh"

# The CLI and the API agree: what `salsa target add` makes reads back through the API as its
# document, what the API writes reads back through `salsa target list --json`, and a bad value is
# refused by both.
check admin.cli --timeout 300 -- bash "$C/cli.sh"
