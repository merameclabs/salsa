#!/usr/bin/env bash
# Gate 26: RDP desktop, thin: IronRDP, GFX and decoding at the gateway. Run with `just gate`. Line
# types: tools/checks/gatelib.sh.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, the RDP tests
#   included (three times).
# - This gate adds required-test lists, the SWP vectors' named cases, black-box checks of rdp
#   targets, opening rdp desktops against FreeRDP's shadow server (with the picture compared to the
#   X server's byte for byte), the opens that must fail, the sandbox and the ends, and the cost: in
#   Chromium on a 1024x768 desktop, and on a 1080p office stream through the dev stats.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test, web.unit
# and e2e checks; these lines stop them from being deleted, renamed or ignored.
check tests.required -- bash "$C0/require-rust-tests.sh" swp_rdp_display_and_input_roundtrip \
  ipc_channels_check_versions ipc_rdp_messages_roundtrip inventory_validates_rdp_targets config_rdp_targets \
  testenv_rdp_sam_line_matches_winpr_hash rdp_tls_accepts_only_the_pinned_certificate \
  rdp_client_asks_for_nla_and_the_text_profile gfx_commands_translate_to_display_messages \
  gfx_rejects_what_it_cannot_forward gfx_drops_repaints_that_change_nothing gfx_acks_follow_salsa_frame \
  gfx_translation_fuzz_smoke rdp_input_reaches_the_target_and_is_released rdp_pointer_shapes_become_cursor_shapes \
  frame_composes_layout_epochs frame_decodes_planar_bit_exact frame_decodes_uncompressed \
  frame_damage_counts_changed_pixels frame_reports_done_frames frame_rejects_a_broken_display_stream \
  rdp_sessions_refuse_rects frames_done_and_scancodes_reach_the_adapter frame_queue_backpressure_keeps_its_order \
  v_viewers_get_the_current_cursor
check web.unit.required -- bash "$C/web-unit-required.sh"
check e2e.required -- bash "$C/e2e-required.sh"

# RDP's SWP messages and fields have golden vectors (CHANNEL:Type), and their named cases.
check swp.vectors -- bash "$C0/vectors-cover.sh" --min-total 255 --min-invalid 138 \
  16:Layout 16:DeleteSurface 16:MapSurfaceToOutput 16:Codec 1:Scancode 0:Open
check swp.vector-cases -- bash "$C/vector-cases.sh"

# Black-box behaviour, from the scripts beside this file.
check rdp.targets -- bash "$C/targets.sh"
check rdp.open -- bash "$C/open.sh"
check rdp.refusals -- bash "$C/refusals.sh"
check rdp.sandbox -- bash "$C/sandbox.sh"
check rdp.ends -- bash "$C/ends.sh"

# Performance on the reference machine. In Chromium: an rdp desktop's first frame and keys over V,
# on a 1024x768 shadow server.
measure rdp --timeout 900 -- bash "$C/rdp-perf.sh"
metric rdp rdp_first_frame_p50 .first_frame_ms.p50 le 800 ms "T4: RDP first frame < 1.5 s (LAN, p50). Expected about 400: V's 369 (gate 25) plus RDP's ~25 ms handshake"
metric rdp rdp_first_frame_p95 .first_frame_ms.p95 le 1500 ms "T4, as above"
metric rdp rdp_key_to_present_p50 .key_to_present_ms.p50 le 100 ms "none on the reference machine: T2's photons are the lab rig's; the shadow server's 30 fps polling is ~37 ms of it"
metric rdp rdp_key_to_present_p95 .key_to_present_ms.p95 le 150 ms "none, as above"
metric rdp rdp_key_samples .key_to_present_ms.n ge 50 keys "keys measured over V"
# On a 1920x1080 office stream (typing and scrolling), through the dev stats.
measure rdp_office --timeout 600 -- bash "$C/office.sh"
metric rdp_office rdp_frame_cpu .frame_cpu_pct le 20 % "T5f: decode <= 10% of a core for office content; this target sends the whole 1080p screen as one Planar stream at every change, a worst case. Expected about 10"
metric rdp_office rdp_planar_decode_p50 .planar_decode_ms.p50 le 12 ms "T5f's decode: one 1920x1080 Planar screen, 5.4 ms on the reference machine. The decoding thread's CPU time, which a busy machine doesn't stretch"
metric rdp_office rdp_frame_memory .frame_mb le 60 MB "T5f: <= 60 MB per 1080p session with SMALL_CACHE; no GFX cache here. Expected about 25"
metric rdp_office rdp_adapter_cpu .adapter_cpu_pct le 10 % "T5: <= 3 vCPU per Gbps relayed, about 10% of a core at this target's ~34 Mbps of 1080p repaints. Expected about 3"
metric rdp_office rdp_adapter_pss .adapter_pss_mb le 32 MB "T5: <= 20 MB PSS at p99 (lean); D1: ~2.5 MB of ZGFX history. Expected about 15"
metric rdp_office rdp_unacked_max .unacked_max le 6 frames "D6: acks follow salsa frame; the source slows to 30/(unacked+1) fps. Expected 1-2"
metric rdp_office rdp_office_forwarded .forwarded ge 50 frames "frames with changes forwarded in the window"
