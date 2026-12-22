#!/usr/bin/env bash
# Gate 24: VNC desktop, thin: RFB client and the display model. Run with `just gate`. Line types:
# tools/checks/gatelib.sh.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, the desktop tests
#   included (three times).
# - This gate adds required-test lists, the SWP vectors' named cases, black-box checks of VNC
#   targets, opening desktops, the adapter's sandbox, recordings and the agents' refusal, and the
#   desktop's performance in Chromium.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test, web.unit
# and e2e checks; these lines stop them from being deleted, renamed or ignored.
check tests.required -- bash "$C0/require-rust-tests.sh" swp_display_channels_roundtrip \
  ipc_channels_check_versions vnc_auth_response_matches_x11vnc rfb_handshake_outcomes \
  rfb_rejects_malformed_updates rfb_updates_translate_to_display_messages \
  vnc_requests_one_update_at_a_time vnc_input_reaches_the_target_and_is_released \
  vnc_recording_records_the_display_stream inventory_validates_vnc_targets config_vnc_targets \
  desktop_viewers_start_at_an_epoch desktop_recordings_verify_and_export
check web.unit.required -- bash "$C/web-unit-required.sh"
check e2e.required -- bash "$C/e2e-required.sh"

# The display's SWP messages have golden vectors (CHANNEL:Type), and their named cases.
check swp.vectors -- bash "$C0/vectors-cover.sh" --min-total 217 --min-invalid 115 \
  16:Epoch 16:CreateSurface 16:Codec 16:SurfaceToSurface 16:FrameBegin 16:FrameEnd \
  4:CursorShape 1:Pointer 1:KeySym 1:Notice 0:Open
check swp.vector-cases -- bash "$C/vector-cases.sh"

# Black-box behaviour, from the scripts beside this file.
check vnc.targets -- bash "$C/targets.sh"
check vnc.open -- bash "$C/open.sh"
check vnc.sandbox -- bash "$C/sandbox.sh"
check vnc.recording -- bash "$C/recording.sh"
check vnc.agents -- bash "$C/agents.sh"

# Performance on the reference machine, in Chromium, against a 1024x768 x11vnc desktop.
measure desktop --timeout 900 -- bash "$C/perf.sh"
metric desktop desktop_first_frame_p50 .first_frame_ms.p50 le 500 ms "T4: first frame < 0.5 s for SSH, < 1.5 s for RDP (LAN, p50)"
metric desktop desktop_first_frame_p95 .first_frame_ms.p95 le 1000 ms "T4, as above"
metric desktop desktop_key_to_present_p50 .key_to_present_ms.p50 le 100 ms "none: T2 is the lab rig's; x11vnc's polling is ~33 ms of it"
metric desktop desktop_key_to_present_p95 .key_to_present_ms.p95 le 150 ms "none, as above"
metric desktop desktop_key_samples .key_to_present_ms.n ge 50 keys "keys measured"
metric desktop desktop_adapter_pss .adapter_pss_mb le 24 MB "T5: <= 20 MB PSS p99 (lean); T5f: <= 60 MB per full 1080p session"
