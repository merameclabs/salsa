#!/usr/bin/env bash
# Gate 36: H.264 passthrough and the Video profile. Run with `just gate`. Line types:
# tools/checks/gatelib.sh.
# - Gate 00 builds everything and runs every Rust, web and e2e test, the new ones included (the e2e
#   suite three times; the @h264-perf test in its short version).
# - Salsa's own H.264 (salsa frame's decoder, `[rdp] h264_decoder`) is a cargo feature, `h264`,
#   that no shipped build has, and gate 00's build is the one that ships. So the checks of what
#   only a build with it does run against tools/checks/h264-build.sh's (the step `build.h264`,
#   which only they need): `rust.h264`, `probe.h264`, `pt.h264` and the measure. They are deep
#   (tools/checks/gates.toml): a second release build is minutes no change waits for.
# - This gate adds required-test lists, the SWP vectors' named cases, and black-box checks:
#   - the probe's two profiles on the reference machine's AVC420 and AVC444v2 hosts, salsa frame's
#     decode and its colours, and a recording's replay;
#   - the Video profile through salsa serve: who gets it, the config's refusals, AVC420 and
#     AVC444v2, a return at an Epoch over a new IDR, and a joiner on V.
# - Its measure: the browser's and salsa frame's cost of 1080p AVC420, its decode time, and its
#   bytes against Progressive's.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test, web.unit
# and e2e checks; these lines stop them from being deleted, renamed or ignored.
check tests.required -- bash "$C0/require-rust-tests.sh" swp_avc_codecs_roundtrip \
  ipc_open_rdp_profile_roundtrip ipc_channels_check_versions \
  sps_rewrite_tags_colour_and_limits_reordering sps_rewrite_is_a_pure_function_of_the_sps \
  sps_limits_refuse_what_salsa_frame_and_browsers_may_not_decode avc_bitmap_streams_parse_and_rebuild \
  nal_units_round_trip_emulation_prevention codec_string_and_picture_size_from_the_sps \
  video_profile_advertises_avc avc_payloads_are_checked_rewritten_and_forwarded \
  the_first_h264_frame_of_a_surface_is_an_idr rdp_config_checks_profile_and_decoder \
  rdp_profile_follows_config_open_and_agent \
  the_server_makes_av1_and_the_broker_takes_what_its_opener_decodes
check web.unit.required -- bash "$C/web-unit-required.sh"
check e2e.required -- bash "$C/e2e-required.sh"

# The three codecs have golden vectors (CHANNEL:Type), and their named cases.
check swp.vectors -- bash "$C0/vectors-cover.sh" --min-total 313 --min-invalid 166 16:Codec
check swp.vector-cases -- bash "$C/vector-cases.sh"

# The build with Salsa's own H.264, beside the one that ships: target/h264/release.
check build.h264 --timeout 2400 -- bash "$REPO_ROOT/tools/checks/h264-build.sh"
# (SALSA_H264_BIN and SALSA_H264_DEV_BIN: the e2e tests' `video` server and their salsa-dev, for
# the measure's Playwright run.)
H264=(env "SALSA_BIN=$REPO_ROOT/target/h264/release/salsa" "SALSA_DEV_BIN=$REPO_ROOT/target/h264/release/salsa-dev"
  "SALSA_H264_BIN=$REPO_ROOT/target/h264/release/salsa" "SALSA_H264_DEV_BIN=$REPO_ROOT/target/h264/release/salsa-dev")

# The Rust tests that only that build compiles: these named ones exist there, and all of the
# crates' tests pass with the feature on (rust-h264.sh). The first two were `tests.required`'s,
# above, until the decoder became a feature.
check rust.h264 --timeout 2400 -- bash "$C/rust-h264.sh" frame_decodes_h264_main_views_only \
  frame_converts_bt709_full_range_as_freerdp a_model_that_counts_h264_draws_none_of_it \
  a_primed_picture_starts_its_stream_with_an_idr \
  an_access_unit_that_doesnt_decode_leaves_no_reference_until_a_key_frame \
  host_fixtures_replay_to_their_recorded_pictures rdp_config_checks_profile_and_decoder \
  encode_makes_key_frames_and_refines the_watch_rung_has_three_temporal_layers

# The real hosts' AVC fixtures replay to their recorded pictures (gate 42's script, which on the
# build that ships holds them only to stopping for want of the decoder).
check s1.fixtures.h264 -- "${H264[@]}" SALSA_H264_BUILD=1 python3 -I "$REPO_ROOT/checks/42-m2-interop-gate-and-milestone/fixtures.py"

# Black-box: the probe on the reference machine's AVC hosts; and the Video profile through salsa
# serve.
check probe.h264 -- "${H264[@]}" bash "$C/probe-h264.sh"
check pt.h264 -- "${H264[@]}" bash "$C/h264.sh"

# Performance on the reference machine: 15 s of a 1920x1080 AVC420 desktop playing a video, in
# Chromium, with the CPUs kept awake; and the same video's bytes from a Progressive desktop.
measure pt_h264 --timeout 600 -- "${H264[@]}" bash "$C/h264-perf.sh"
metric pt_h264 h264_client_cpu .client_cpu_pct le 150 % "T7: <= 25% of a core on the H.264 path at 1080p60 on the reference laptop with hardware decode; here the renderer processes, software decode and SwiftShader's upload, the GPU process apart. Expected about 50"
metric pt_h264 h264_decode_p50 .decode_ms.p50 le 20 ms "T7: decoder lag 0. A view's chunk to its picture; a decoder that holds a frame reads about the 31 ms frame interval. Expected about 6"
metric pt_h264 h264_decode_p95 .decode_ms.p95 le 50 ms "T7, as above"
metric pt_h264 h264_fps .fps ge 15 fps "presents a second. Expected about 30"
metric pt_h264 h264_frame_cpu .frame_cpu_pct le 60 % "T5f (Video): + 0.7-1.4 cores per full-motion 1080p60 AVC444 session in software; here salsa frame's OpenH264 on 1080p30 AVC420 with a 640x360 video. Expected about 15"
metric pt_h264 h264_bytes_ratio .bytes_ratio le 0.5 ratio "T6: >= 2x lower bandwidth on video. AVC420 against Progressive, the same desktop and video; AVC420 measured 1.3 Mbit/s"
metric pt_h264 h264_samples .decode_ms.n ge 300 views "views decoded in the window"
