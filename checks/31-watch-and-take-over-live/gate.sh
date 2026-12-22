#!/usr/bin/env bash
# Gate 31: Watch and take over: live view and the input lease. Run with `just gate`. Line types:
# tools/checks/gatelib.sh.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, the new ones included
#   (watch.spec.ts, three times).
# - This gate adds the required-test lists, the SWP vectors and black-box checks against salsa
#   serve: an agent through gate 30's desk.py (MCP as --dev's agent) or gate 22's helpers (login
#   mode), a watcher through `salsa-dev probe watch`, the page API through curl, and the targets'
#   own evidence (the fake desktop's input log, the job's screen, the target's processes). Its
#   measure times a watcher's first frame and first screen, a holder's echo and a revoke.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored or skipped. They run in gate 00's
# rust.test, web.unit and e2e checks; these lines stop them from being deleted, renamed or ignored.
# The last five are earlier gates' tests.
check tests.required -- bash "$C0/require-rust-tests.sh" lease_and_cursor_position_codecs_follow_their_rules \
  watch_mode_follows_a_job_and_writes_no_query_replies recorders_take_lease_marks_and_no_other_events \
  lease_marks_play_as_markers the_lease_moves_between_agent_paused_and_person \
  a_revoke_stops_the_act_and_releases_what_it_holds calls_answer_the_lease_before_anything_else \
  hand_back_invalidates_steps_and_returns_the_lease watchers_join_an_agent_desktop_by_its_handle \
  only_the_lease_holder_drives_a_watched_session cursor_position_reaches_viewers_at_most_every_33_ms \
  a_tty_job_is_watched_through_a_watch_session lease_operations_are_audited_and_marked \
  agents_sessions_and_leases_are_the_users_own \
  ipc_channels_check_versions hello_detects_a_version_mismatch mcp_confirms_through_elicitation \
  mcp_tool_definitions_follow_the_rules request_checks_follow_sec_fetch_site
check e2e.required -- bash "$C/e2e-required.sh"
check web.unit-required -- bash "$C/web-unit-required.sh"

# New protocol messages have golden vectors (CHANNEL:Type): control 18 and cursor 2.
check swp.vectors -- bash "$C0/vectors-cover.sh" --min-total 287 --min-invalid 157 0:Lease 4:CursorPosition

# Black-box behaviour.
check watch.list -- bash "$C/list.sh"
check watch.lease --timeout 600 -- bash "$C/lease.sh"
check watch.desktop --timeout 600 -- bash "$C/desktop.sh"
check watch.terminal --timeout 600 -- bash "$C/terminal.sh"
check watch.users --timeout 600 -- bash "$C/users.sh"

# Performance on the reference machine: release builds, salsa serve --dev, an x11vnc testenv (1024 x
# 768), the fake desktop and dev-ssh, watched with salsa-dev probe watch.
measure watch --timeout 900 -- bash "$C/perf.sh"
metric watch watch_first_frame_p50 .first_frame_ms.p50 le 500 ms "T4: first frame < 0.5 s (SSH), < 1.5 s (RDP), LAN, p50; gates 24 and 25 hold a VNC desktop's to 500 ms. Expected about 150: the encoder's hold lifts and a key frame is encoded"
metric watch watch_first_frame_p95 .first_frame_ms.p95 le 1000 ms "T4, as above"
metric watch watch_job_first_screen_p50 .job_screen_ms.p50 le 1000 ms "T4: SSH < 0.5 s. Expected about 400: gate 01's open (<= 300) and the job's output replayed"
metric watch watch_job_first_screen_p95 .job_screen_ms.p95 le 2000 ms "T4, as above"
metric watch takeover_echo_p50 .echo_ms.p50 le 50 ms "T3: echo by RTT + 2 ms on a person's own session (gate 01: 3 ms); a watched job adds its FIFO, its terminal, its spool file and tail -f. Expected about 15"
metric watch takeover_echo_p95 .echo_ms.p95 le 100 ms "T3, as above"
metric watch lease_revoke_p50 .revoke_ms.p50 le 50 ms "T10: a kill <= 2 s at p99; a take-over stops the agent's act as a kill does. Expected about 5"
metric watch lease_revoke_p95 .revoke_ms.p95 le 150 ms "T10, as above"
metric watch watch_echo_samples .echo_ms.n ge 50 keys "keys measured"
