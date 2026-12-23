#!/usr/bin/env bash
# Gate 25: V: gateway H.264 decoded with WebCodecs. Run with `just gate`. Line types:
# tools/checks/gatelib.sh.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, the V tests
#   included (three times).
# - This gate adds required-test lists, the SWP vectors' named cases, black-box checks of the
#   display processes, opening desktops over V, their failures and their cgroups, and V's cost and
#   latency: in Chromium on a 1024x768 desktop, and on a 1080p office stream.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test, web.unit
# and e2e checks; these lines stop them from being deleted, renamed or ignored.
check tests.required -- bash "$C0/require-rust-tests.sh" swp_video_channel_roundtrip \
  ipc_channels_check_versions ipc_display_process_messages_roundtrip full_sessions_start_three_processes \
  frame_composes_the_display_stream frame_rejects_a_broken_display_stream frame_offers_one_sealed_picture_at_a_time \
  encode_checks_the_picture_memfd encode_converts_with_bt709_full_range encode_makes_key_frames_and_refines \
  encode_scales_desktops_beyond_h264_limits encode_caps_access_units v_viewers_start_at_a_key_frame \
  display_failure_ends_the_session config_full_session_classes
check web.unit.required -- bash "$C/web-unit-required.sh"
check e2e.required -- bash "$C/e2e-required.sh"

# V's SWP messages and fields have golden vectors (CHANNEL:Type), and their named cases.
check swp.vectors -- bash "$C0/vectors-cover.sh" --min-total 233 --min-invalid 124 \
  17:VideoConfig 17:VideoFrame 0:Open 0:Join 0:Resume 0:Closed
check swp.vector-cases -- bash "$C/vector-cases.sh"

# Black-box behaviour, from the scripts beside this file.
check video.processes -- bash "$C/processes.sh"
check video.open -- bash "$C/open.sh"
check video.failures -- bash "$C/failures.sh"
check video.cgroups -- bash "$C/cgroups.sh"

# Performance on the reference machine. In Chromium: V's first frame and keys on a 1024x768 x11vnc
# desktop, against rects in the same run, and text legibility on a 1920x1080 corpus.
measure video --timeout 900 -- bash "$C/video-perf.sh"
metric video v_first_frame_p50 .first_frame_ms.p50 le 500 ms "T4: first frame < 0.5 s for SSH (LAN, p50); gate 24 holds VNC to it"
metric video v_first_frame_p95 .first_frame_ms.p95 le 1000 ms "T4, as above"
metric video v_key_to_present_p50 .v_key_to_present_ms.p50 le 100 ms "none on the reference machine: T2's photons are the lab rig's"
metric video v_key_to_present_p95 .v_key_to_present_ms.p95 le 150 ms "none, as above"
metric video v_added_latency_p50 .v_added_ms le 20 ms "T2v: software V <= passthrough + 20 ms at p50 (V p50 minus rects p50, same run)"
metric video v_key_samples .v_key_to_present_ms.n ge 50 keys "keys measured over V"
metric video v_text_luma_psnr_min .text_luma_psnr_db.min ge 42 dB "T8: V text legibility on the corpus (luma PSNR, after refinement)"
# On a 1920x1080 office stream (typing and scrolling), through the dev stats. office.sh keeps every
# CPU awake for the window (tools/keep-awake): the reference machine's host slows a vCPU that just
# woke, and these two processes wake 20 times a second, so their CPU time read 4.3-15.3 % and
# 0.3-0.6 % for the same work as the host's state changed. Awake they read 2.7 % and 0.1 %. The two
# CPU limits were the plan's 15 and 10, and came down with the readings: 6 is about twice the
# reading (README §6), and 3 is the 10 scaled as the reading fell, 0.3 to 0.1.
measure office --timeout 600 -- bash "$C/office.sh"
metric office v_encode_cpu .encode_cpu_pct le 6 % "T5v: software <= 15% of a core per office-content 1080p stream. Every CPU awake; expected about 2.7"
metric office v_frame_cpu .frame_cpu_pct le 3 % "T5f: decode <= 10% of a core per active session. Every CPU awake; expected about 0.1"
metric office v_gateway_p50 .gateway_ms.p50 le 10 ms "T2v: the gateway's share of software V's 20 ms"
metric office v_gateway_p95 .gateway_ms.p95 le 20 ms "T2v, as above"
metric office v_frame_memory .frame_mb le 60 MB "T5f: <= 60 MB per full 1080p session (PSS plus the picture memfd)"
metric office v_encode_pss .encode_pss_mb le 110 MB "none: T5v budgets CPU. libaom's encoder at 1080p: expected about 86 (OpenH264's, which the limit was 72 for, held about 30 less: display-and-media §7.2's measurements)"
metric office v_office_kbps .kbps le 8000 kbps "none: T6 is S3's; the 1080p bitrate rule's 8 Mbps"
metric office v_office_frames .frames ge 100 frames "access units made in the window"
