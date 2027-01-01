#!/usr/bin/env bash
# The store on two stores: the seam that owns the connection, a migration for
# each store, the throwaway Postgres the tests run on, and the tests that hold both stores to one
# behaviour.
# areas: rust
# (The seam's rule reads every crate's sources and manifests, and the tests are the Rust tree's.)
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"

# No file under crates/ outside crates/salsa-control/src/db/ names rusqlite or the Postgres
# client, and each migration after Postgres's baseline is written for both stores.
check seam --timeout 30 -- python3 -I "$C/seam.py"
# A migration takes no number of its own: none after store.rs's NUMBERED is named by one or writes
# its version, and no test (crates/) or gate line (checks/) writes a later version by number.
check versions --timeout 30 -- python3 -I "$C/versions.py"
# A migration keeps the salsa before it running (a cluster's rolling upgrade): one after store.rs's
# ROLLING_AFTER that drops, renames or retypes what an older salsa reads fails, saying the rule,
# unless its first line says since when no salsa reads it.
check rolling --timeout 30 -- python3 -I "$C/rolling.py"
check seam.unit --timeout 60 -- python3 -m unittest discover -s "$C" -p 'test_*.py'
# tools/pg-scratch starts a server that answers, and leaves nothing behind however it ends.
check pg-scratch --timeout 180 -- bash "$C/pg-scratch.sh"
# The tests that hold the two stores to one behaviour. The first runs every test of salsa-control
# again on a throwaway Postgres, so a store module's test added later runs on both stores with
# nothing written for it (`00.rust.test` runs it, as it does every Rust test).
check postgres.tests-required -- bash "$C0/require-rust-tests.sh" \
  every_test_of_this_crate_passes_on_postgres \
  schema_is_the_same_on_both_stores \
  a_store_opens_on_a_postgres_database_by_its_url \
  the_tests_stores_are_on_the_store_the_run_names \
  four_connections_appending_at_once_leave_a_chain_that_verifies \
  an_invitation_accepted_on_two_connections_at_once_is_used_once \
  a_code_typed_on_two_connections_at_once_enrols_one \
  one_writer_at_a_time_and_readers_beside_it \
  a_beat_waits_for_no_other_writer_on_postgres \
  a_beat_and_a_giving_up_at_once_never_both_count \
  a_beat_goes_on_while_every_connection_waits_for_the_writer_lock \
  a_statement_that_fails_leaves_its_transaction_usable \
  a_deferred_transaction_reads_one_snapshot \
  a_read_only_connection_refuses_a_write \
  values_of_every_class_go_in_and_come_back \
  the_dialect_means_the_same_on_both_stores \
  a_password_login_is_scram_and_a_refusal_says_why \
  a_login_over_tls_is_verified_and_bound_to_the_channel \
  tls_verifies_the_server_s_certificate_by_the_ca_and_the_host_name \
  sslmode_and_ca_file_go_together_or_are_refused_with_why \
  a_connection_that_ends_fails_as_one_and_stays_failed \
  translate_spells_a_statement_for_postgres \
  a_store_copied_to_postgres_is_the_same_there \
  a_copy_cut_off_half_way_leaves_nothing_and_runs_again

# A Postgres store that is away: a store that stops answering fails a call within the client's read
# timeout, and a connection Postgres closed while idle is lost before it is used, over TLS too;
# the edge's pool drops what Postgres ended and carries on; the audit queue holds what it couldn't
# write while the store was away and writes it in order when it is back; a store that is away is
# 503 store_away. And for an agent: a proof, a client assertion or a ticket whose
# use the store can't record is refused as that, not as replayed, and an agent's call then is 503
# store_away over REST, MCP and the dev probe, its token request 503 temporarily_unavailable.
# And on a cluster: a token or ticket another node signed, with a key
# this node couldn't read from the away store, is refused store_away, not as a bad signature.
check away.tests-required -- bash "$C0/require-rust-tests.sh" \
  a_use_the_store_cant_record_is_refused_as_that_not_as_a_replay \
  a_ticket_whose_use_the_store_cant_record_is_refused_as_that \
  an_agent_s_call_while_the_store_is_away_is_store_away_not_unauthenticated \
  another_node_s_token_while_the_store_is_away_is_store_away_not_a_bad_signature \
  another_node_s_ticket_while_the_store_is_away_is_store_away_not_a_bad_signature \
  another_node_s_token_while_the_store_is_away_is_store_away_not_unauthenticated \
  another_node_s_client_token_while_the_store_is_away_is_store_away_not_unauthenticated \
  a_store_that_stops_answering_fails_a_call_within_the_read_timeout \
  a_connection_the_server_closed_while_idle_is_lost \
  a_tls_connection_is_lost_when_closed_idle_or_silent \
  a_node_carries_on_when_postgres_ends_its_connections \
  entries_made_while_the_store_is_away_are_written_in_order_when_it_is_back \
  a_store_that_is_away_is_store_away_not_internal

# The same, black-box: a salsa serve --dev on a throwaway Postgres ([store] url) whose
# Postgres is stopped for 30 s under two open terminal sessions: one keeps echoing throughout, the
# other closes cleanly meanwhile; a launch is refused 503 store_away, and so are the dev agent's
# REST and MCP calls with the token it had (a new agent's token request: temporarily_unavailable);
# with Postgres back the first launch works and a new session answers, the agent's calls work with
# its old token, with no restart, and the audit log has what was made meanwhile and verifies. On
# main (gates.toml's [deep]): it takes about 45 s.
check away --timeout 300 -- env SALSA_BIN="$REPO_ROOT/target/release/salsa" \
  SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev" python3 -I "$C/away.py"

# A store that an earlier release made (released/: a small server's state as `salsa store backup`
# wrote it, and what that release's API said of it), black-box: a start moves it, a backup kept
# first, and removes the copy a killed backup left; the API says all that it said; its target opens,
# its sleeping run stops, its recordings and audit log verify; the backup kept is the store as it
# was. A new node with a mistyped `--join` token is refused and leaves it byte for byte, on SQLite
# and on Postgres; one with the instance's file keeps a backup before it moves it. A release's own
# is made with that release's binary: `SALSA_BIN=… update.py make VERSION-schema-N`.
check update --timeout 180 -- env SALSA_BIN="$REPO_ROOT/target/release/salsa" \
  SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev" python3 -I "$C/update.py"

# The SQLite store under a burst of agents: on SQLite the edge's connections commit as one group
# (a commit writes the log and holds the write lock for that alone; the calls that changed
# something wait together for one sync of it), a store that was busy past its timeout says to try
# again as an away one does (503 store_away, a token request 503 temporarily_unavailable), never
# `internal` or `server_error`, and the audit's writer appends what is queued in one transaction,
# an entry the store refuses lost alone.
check burst.tests-required -- bash "$C0/require-rust-tests.sh" \
  the_commits_that_wait_at_once_share_one_sync \
  a_sync_that_fails_fails_the_commits_it_covered \
  a_connection_in_a_commit_group_settles_what_it_changed \
  a_use_the_store_cant_record_is_refused_as_that_not_as_a_replay \
  an_agent_s_call_while_the_store_is_busy_is_told_to_retry_not_internal \
  a_busy_store_is_store_away_not_internal \
  entries_queued_together_are_appended_in_one_transaction \
  an_entry_the_store_refuses_is_lost_alone
# Black-box, a salsa serve --dev on SQLite whose every sync of the disk is slowed (slow_sync.c),
# with agents that ask for a token with every call (burst.sh, burst.py):
# - one sync of the store's log stalls for 6 s, longer than the store waits for its lock: the
#   observes made meanwhile (one every 3 s) are answered when it ends, none refused. Before, each
#   was 500 `the store failed` after 5 s;
# - 60 agents' session_opens in the same second, then 20 observes a second for 3 s, on a 20 ms
#   sync: every one answered, and after the stop that follows the audit holds every open, close
#   and observe and verifies. Before, half the opens were 500. The full-size numbers (200 opens,
#   67 calls a second for 60 s, a 4 ms sync) are burst.sh's defaults, a few minutes by hand: the
#   line's are as many commits queued behind one another on a fraction of the processes.
check burst.stall --timeout 120 -- env SALSA_BIN="$REPO_ROOT/target/release/salsa" \
  SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev" bash "$C/burst.sh" stall
check burst.agents --timeout 120 -- env SALSA_BIN="$REPO_ROOT/target/release/salsa" \
  SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev" BURST_SYNC_MS=20 BURST_OPENS=60 BURST_RATE=20 \
  BURST_SECONDS=3 bash "$C/burst.sh" agents
