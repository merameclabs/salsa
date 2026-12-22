#!/usr/bin/env bash
# Gate 34: GFX acks, resume and the hidden-tab lifecycle. Run with `just gate`. Line types:
# tools/checks/gatelib.sh.
# - Gate 00 builds everything and runs every Rust, web and e2e test, the new ones included (the e2e
#   suite three times).
# - This gate adds required-test lists, the SWP vectors' named cases, and black-box checks of the
#   egress pacer, resume within the replay bound, and the hidden-tab lifecycle, with salsa-dev's
#   probe as the passthrough client.
# - Its measures: passthrough over an emulated client link (a 100 ms round trip, and 8 Mbit/s), in
#   a network namespace; and the browser's cost while hidden and away.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test, web.unit
# and e2e checks; these lines stop them from being deleted, renamed or ignored.
check tests.required -- bash "$C0/require-rust-tests.sh" swp_feedback_and_resume_roundtrip \
  ipc_acks_and_output_roundtrip ipc_channels_check_versions acks_keep_the_windows_rules \
  acks_carry_the_queue_depth suppress_output_toggles_the_target egress_pacer_acks_ahead_of_presents \
  backlogged_or_overdue_primary_falls_back_to_presented hidden_primary_never_paces_full \
  away_primary_lapses_in_full_and_suppresses_in_lean visible_again_restarts_v_from_a_key_frame \
  resume_within_the_replay_bound_continues_passthrough resume_beyond_the_bound_gets_v_or_lean_session \
  detached_lean_session_pauses_acks_and_suppresses received_is_checked lost_restarts_or_ends_the_picture \
  quic_send_window_follows_the_rate wss_sockets_keep_little_unsent \
  acks_follow_the_primary_and_salsa_frame egress_served_follows_the_table \
  lean_session_ends_when_its_primary_leaves acks_fall_back_when_the_passthrough_primary_resumes \
  presented_is_checked the_encoder_is_held_without_a_v_viewer
check web.unit.required -- bash "$C/web-unit-required.sh"
check e2e.required -- bash "$C/e2e-required.sh"

# The new SWP messages and values have golden vectors (CHANNEL:Type), and their named cases.
check swp.vectors -- bash "$C0/vectors-cover.sh" --min-total 309 --min-invalid 166 \
  0:Resume 0:Resumed 0:Closed 2:Received 2:Visibility 2:Lost
check swp.vector-cases -- bash "$C/vector-cases.sh"

# Black-box: the egress pacer and queueDepth, resume within the replay bound
#, and hidden, away, visible and Lost.
check pt.acks -- bash "$C/acks.sh"
check pt.resume -- bash "$C/resume.sh"
check pt.visibility -- bash "$C/visibility.sh"

# Performance on the reference machine. Passthrough over an emulated client link, in a network
# namespace whose loopback shapes only the edge's port: a lean 1024x768 Progressive testenv playing
# a video, and the probe holding it 25 s over each transport.
measure pt_wan --timeout 900 -- bash "$C/wan.sh"
metric pt_wan wan_rtt100_wss_fps .rtt100.wss.fps ge 24 fps "D6: the primary's egress paces the acks, so a 100 ms round trip no longer holds the source to it. Acks after the presents gave 14.5; loopback 32. Expected about 30"
metric pt_wan wan_rtt100_wt_fps .rtt100.webtransport.fps ge 24 fps "D6, as above, over WebTransport. Acks after the presents gave 14.1"
metric pt_wan wan_shaped_wss_queue_p95 .shaped.wss.queue_p95 le 2.0 intervals "S3: ack shaping keeps p95 queueing <= 2 frame intervals; 8 Mbit/s to the client and 20 ms each way, less the netem delay and each frame's own transfer"
metric pt_wan wan_shaped_wt_queue_p95 .shaped.webtransport.queue_p95 le 2.0 intervals "S3, as above, over WebTransport"
metric pt_wan wan_shaped_wss_kbps .shaped.wss.kbps ge 4800 kbit/s "the pacer mustn't starve the link: 60% of 8 Mbit/s. Acks after the presents gave 6,425"
metric pt_wan wan_shaped_wt_kbps .shaped.webtransport.kbps ge 4800 kbit/s "as above, over WebTransport. 6,355"

# The browser's cost while hidden and away, on a 1080p Progressive office stream, with the CPUs kept
# awake.
measure pt_lifecycle --timeout 600 -- bash "$C/lifecycle-perf.sh"
metric pt_lifecycle lifecycle_away_cpu .away_cpu_pct le 15 % "display-and-media §8.4: an away page closes its decoder and the gateway stops its stream; renderer processes only. Visible is about 65 (gate 33's pt_client_cpu). Expected under 5"
metric pt_lifecycle lifecycle_hidden_presents .presents_while_hidden le 0 presents "§8.4: a hidden page presents nothing, and keeps decoding"
metric pt_lifecycle lifecycle_return_p50 .return_ms.p50 le 1000 ms "R2: a quick return; from visible to the first present, a V key frame at 1080p. Expected about 200"
