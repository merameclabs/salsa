#!/usr/bin/env bash
# Gate 41: desktop recording playback. Run with `just gate`. Line types:
# tools/checks/gatelib.sh.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, the new ones
#   included (the e2e suite three times; the @play-perf test in its short version).
# - This gate adds required-test lists, and black-box checks with salsa serve --dev, the vnc and rdp
#   testenvs and the dev probe: the records endpoint and the pointer and sound records, an
#   agent's act while the recording is frozen, and `salsa-dev rec picture` against the X screen.
# - Its measure: the player's ready, seek and present times on a 1080p Progressive recording, and
#   the records endpoint's throughput and memory.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored or skipped. They run in gate 00's
# rust.test, web.unit and e2e checks; these lines stop them from being deleted, renamed or ignored.
check tests.required -- bash "$C0/require-rust-tests.sh" \
  pointer_and_audio_records_have_their_rules_and_names \
  verify_reader_reads_as_verify_does_and_stops_at_a_torn_tail \
  rdp_sound_frames_are_recorded_as_audio_records \
  vnc_pointer_positions_are_recorded_when_they_move \
  rdp_pointer_positions_are_recorded_when_they_move \
  frozen_input_records_no_pointer \
  records_follow_the_casts_access_rules \
  records_send_the_summary_every_record_and_the_end \
  records_from_a_time_start_at_the_epoch_of_its_last_frame \
  records_summary_lists_epochs_calls_and_marks \
  records_of_an_invalid_recording_send_nothing \
  records_stop_when_a_segment_changes_after_it_was_verified \
  records_refuse_a_bad_from_ms \
  act_is_refused_while_the_recording_is_frozen \
  an_act_stops_when_the_recording_freezes \
  rec_picture_is_the_composite_after_the_last_frame_end \
  rec_picture_skips_display_records_after_a_lost_record
check web.unit.required -- bash "$C/web-unit-required.sh"
check e2e.required -- bash "$C/e2e-required.sh"

# Black-box behaviour.
check play.records -- bash "$C/records.sh"
check play.act -- bash "$C/act-frozen.sh"
check play.picture -- bash "$C/picture.sh"

# Performance on the reference machine, every CPU kept awake.
measure play --timeout 900 -- bash "$C/play-perf.sh"
metric play play_ready_p50 .ready_ms.p50 le 1500 ms "none in the plan: playback starts promptly. From the player page's load to ready: the edge verifies the whole recording first, about 50 MB here at about 570 MB/s. Expected about 400"
metric play play_ready_p95 .ready_ms.p95 le 3000 ms "none, as above"
metric play play_ff_x .ff_x ge 2 ratio "none: a seek decodes from the Epoch before it. Recorded ms per wall ms seeking from 0 to the end of the shadow server's whole-screen 1080p Progressive at about 30 fps, decoded across the pool at about 6.6 ms a frame (gate 33's pt_frame_p50) without drawing. Expected about 4"
metric play play_seek_back_p50 .seek_back_ms.p50 le 4000 ms "none: a backward seek to the middle asks the edge again (verified whole) and fast-forwards 5 s. Expected about 1,500"
metric play play_seek_back_p95 .seek_back_ms.p95 le 8000 ms "none, as above"
metric play play_presents_ratio .presents_ratio ge 0.5 ratio "none: at 1x the player shows every recorded frame. Presents over the FrameEnds passed in 4 s. Expected about 1; the limit is about 2x under it, as gate 33's pt_fps"
metric play play_samples .ready_ms.n ge 5 opens "player opens measured"
metric play records_mb_s .records_mb_s ge 50 MB/s "none: playback starts promptly. salsa-dev bench playback: a 64 MB recording's size over the time to its end marker, two passes over it. Expected about 200"
metric play records_rss_mb .records_rss_mb le 32 MB "none: the edge's memory doesn't grow with a recording's size. The edge's VmRSS growth while it sends a 64 MB recording; reading it whole, as /cast does, would add over 128 MB. Expected under 8"
