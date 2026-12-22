#!/usr/bin/env bash
# Gate 27: RDP Windows codecs and the probe. Run with `just gate`. Line types:
# tools/checks/gatelib.sh.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, this gate's
#   included (the e2e suite three times).
# - This gate adds required-test lists, the SWP vectors' named cases, and black-box checks: an rdp
#   desktop whose server sends Progressive, through salsa serve; `salsa rdp probe` on both local
#   targets, with its report, its PNG and its recording; and salsa frame's surfaces against
#   FreeRDP's decoders, on Windows' own ClearCodec payloads and on recordings of both targets.
# - Its measure is a Progressive session's cost on a 1080p office stream, through the dev stats.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test and e2e
# checks; these lines stop them from being deleted, renamed or ignored.
check tests.required -- bash "$C0/require-rust-tests.sh" swp_rdp_fills_and_cache_roundtrip \
  gfx_relays_fills_copies_and_the_cache gfx_checks_fills_copies_and_the_cache gfx_replaces_a_surface_created_again \
  gfx_frames_what_is_drawn_outside_a_frame gfx_drops_repaints_that_change_nothing gfx_rejects_what_it_cannot_forward \
  gfx_translation_fuzz_smoke gfx_recording_replays_to_the_same_messages gfx_fixture_windows_clearcodec_is_current \
  gfx_shadow_progressive_recording_replays frame_decodes_clearcodec_from_windows frame_clearcodec_keeps_its_caches \
  frame_progressive_state_belongs_to_its_surface \
  frame_alpha_changes_no_pixel frame_fills_and_copies_in_layout_epochs frame_cache_stores_pastes_and_evicts \
  frame_rejects_a_broken_display_stream
check e2e.required -- bash "$C/e2e-required.sh"

# The fill and cache SWP messages have golden vectors (CHANNEL:Type), and their named cases.
check swp.vectors -- bash "$C0/vectors-cover.sh" --min-total 273 --min-invalid 149 \
  16:SolidFill 16:SurfaceToCache 16:CacheToSurface 16:EvictCache 16:Codec
check swp.vector-cases -- bash "$C/vector-cases.sh"

# Black-box behaviour, from the scripts beside this file.
check rdp.progressive -- bash "$C/progressive.sh"
check rdp.probe -- bash "$C/probe.sh"
check rdp.differential -- bash "$C/differential.sh"

# Performance on the reference machine: a Progressive session on a 1920x1080 office stream (typing
# and scrolling), through the dev stats. The target repaints its whole screen 32 times a second.
measure rdp_progressive --timeout 600 -- bash "$C/office.sh"
metric rdp_progressive rdp_progressive_decode_p50 .progressive_decode_ms.p50 le 20 ms "T5f: decode <= 10% of a core for office content; here each decode is a whole 1080p screen, 510 tiles, where Windows sends the tiles that changed. The decoding thread's CPU time, which a busy machine doesn't stretch. Expected 8.4"
metric rdp_progressive rdp_progressive_frame_memory .frame_mb le 60 MB "T5f: <= 60 MB per 1080p session with SMALL_CACHE; no cache here. A tile keeps Progressive state only until its final pass, and every tile here is whole quality, so its 24 KB reference alone (12 MB at 1080p; 31 MB when the state was kept). Expected about 53 (52.6 measured; 70.3 when the state was kept)"
metric rdp_progressive rdp_progressive_fps .fps ge 15 fps "D6: acks follow salsa frame, and the source slows to 30/(unacked+1) fps when they are late. Expected 32"
metric rdp_progressive rdp_progressive_unacked_max .unacked_max le 6 frames "D6, as gate 26's rdp_unacked_max. Expected 1-2"
metric rdp_progressive rdp_progressive_forwarded .forwarded ge 450 frames "display frames forwarded in the window: no Progressive repaint is dropped. Expected about 960"
