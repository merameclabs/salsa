#!/usr/bin/env bash
# Gate 57: Recordings: search, playback and skipped lines. Run with `just gate`.
# Line types: tools/checks/gatelib.sh.
# - Gate 00 builds and tests everything, and runs the whole e2e suite three times: the app's
#   Recordings, a recording's player and calls, a tampered recording, who reads which, the skipped
#   lines (app-recordings*.spec.ts, app-skipped-lines.spec.ts), beside the old page's recordings and
#   playback tests unchanged, which now run on @salsa/client's RecordingPlayer.
# - Gate 06's openapi.valid and openapi.live check the five recordings operations with the rest,
#   their binary answers included, and reach their statuses (recording_lines' 200 is this gate's
#   recordings.api); gate 53's api.conventions holds them to the conventions, api.session holds
#   me.auditor, api.generated the generated client, app.rules the product rules, and its bundle
#   budgets the app's size. Gate 41's play.records, play.picture and measure play run the player's
#   engine; gate 52's api.reports and bundle budgets hold the packages' reports and sizes.
# - This gate checks the operations and who reads which black-box, the contract's binary answers in
#   both generated clients, and the packages' new public surface.
# - No measure of its own: nothing here is on a path the plan's targets measure.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test, web.unit
# and e2e checks.
check tests.required -- bash "$C0/require-rust-tests.sh" \
  recordings_list_newest_first_and_filter_by_who_target_kind_and_date \
  the_recordings_list_pages_by_cursor_and_refuses_a_bad_filter a_caller_reads_only_the_recordings_they_may \
  admins_and_auditors_read_every_recording_and_me_says_so \
  a_recording_reads_with_its_verification_and_a_tampered_one_fails_it \
  recording_content_answers_in_order_and_audits_each_playback \
  recording_lines_answer_a_live_terminal_and_refuse_the_rest
check web.unit-required -- bash "$C/web-unit-required.sh"
check e2e.required -- bash "$C/e2e-required.sh"

# The recordings' operations, black-box, in --dev: a live flooded session's lines, the list's
# shape, filters, order and cursor, a recording's verification, cast and records, lines' refusals,
# unknown ids, a tampered recording, the audit, and me.auditor.
check recordings.api --timeout 900 -- bash "$C/recordings.sh"

# Who reads which, black-box, in login mode: a person's own, an admin's and an auditor's every
# one, me.auditor, the old /api/recordings routes gone, and an auditor refused at every admin
# operation api/openapi.json names, changing nothing.
check recordings.readers --timeout 600 -- bash "$C/readers.sh"

# The contract's binary answers: exactly those binary.py names, typed Promise<Response> in
# @salsa/api and bytes in the Python SDK, with the Python test.
check binary.contract -- python3 -I "$C/binary.py"

# The packages' public surface for playback, from their API reports and the elements' source.
check player.surface -- python3 -I "$C/surface.py"
