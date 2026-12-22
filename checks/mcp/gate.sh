#!/usr/bin/env bash
# The agent surface's black-box checks (checks/README.md): MCP, REST and the SDKs.
# areas: mcp
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# REST agents and the lease: POST /sessions/{handle}/wait waits for the hand-back and answers
# lease_returned with what the person did and a desktop's screen then; POST
# /sessions/{handle}/request-human pauses the session as MCP's request_human does, answers an open
# request again, is control_revoked under a person, and its checks come before the handle. The
# lease's refusals name REST's wait. Gate 06's openapi.live covers their bodies and statuses against
# a real server, and gate 48's sdk.tests the Python SDK's
# test_rest_waits_for_the_lease_and_asks_for_a_person.
check rest-lease.tests-required -- bash "$C0/require-rust-tests.sh" \
  a_rest_agent_waits_for_its_lease_to_come_back a_rest_agent_asks_for_a_person

# A person's typing hidden from the agent: after a login or 2fa request, what a watched tty job
# writes while a person who took it over holds it is withheld from the agent's reads (the lease's
# ranges, sized by the adapter before the take-over and after the holder left), `*` in a window and
# left out of a screen on a real OpenSSH, and each result says what it withheld (`withheld`, and a
# line in MCP's text). A read still waiting when the person takes over is read again with the ranges
# as they are when it is answered.
check typing-hidden.tests-required -- bash "$C0/require-rust-tests.sh" \
  a_person_s_typing_after_a_login_request_is_withheld_from_the_agent \
  a_read_waiting_across_a_take_over_hides_the_person_s_typing \
  a_tty_job_s_withheld_output_is_hidden_from_its_reads \
  withheld_output_is_starred_in_windows_and_left_out_of_screens

# A lost connection suspends an agent's session instead of failing it: an ssh session whose adapter
# says its connection closed, and a desktop whose hub ended `target_closed`, suspend as the idle
# timer's do (adapter gone, `session.closed` `suspended`, the handle kept); the next call reconnects
# and says resumed; a call that was waiting is target_unavailable, and a target still unreachable
# leaves it suspended. Then black-box, on an ssh sandbox target behind `testenv wsproxy` and
# websocat, whose connection the front drops (SIGUSR1): the session suspends, the next shell_run
# reconnects it, a job started before the drop is read after it, and no call is session_expired; a
# person's list says each suspended `lost`.
check lost.tests-required -- bash "$C0/require-rust-tests.sh" \
  a_lost_connection_suspends_and_the_next_call_reconnects
check lost.sandbox --timeout 120 -- env SALSA_BIN="$REPO_ROOT/target/release/salsa" \
  SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev" bash "$GATE_DIR/lost.sh"

# The live view through salsa mcp's 2025-11-25 front: a client that opens with initialize and
# declares MCP Apps (VS Code does) has the extension carried upstream in every request's
# clientCapabilities, so the edge gives it _meta.ui and the app-only tools; initialize declares
# resources when the edge's discover does, and the front then serves resources/list and
# resources/read upstream and resources/templates/list (none) itself. Gate 46's apps.mcp runs its
# whole scenario through the front too (apps.py --front).
check apps-front.tests-required -- bash "$C0/require-rust-tests.sh" \
  front_carries_mcp_apps_to_ui_clients

# What a person typed into a tty job stays withheld: the ranges are kept with the job's record in
# the store, as they open and close, and every read of the job takes them from there. Another
# session of the job's run, and a new one after salsa serve starts again on the same state, read the
# person's typing as `*` and are told so.
check typing-kept.tests-required -- bash "$C0/require-rust-tests.sh" \
  what_a_person_typed_into_a_tty_job_stays_withheld_from_other_sessions_and_restarts \
  store_holds_connector_tokens_and_job_owners
check typing-kept -- bash "$C/typing-kept.sh"
