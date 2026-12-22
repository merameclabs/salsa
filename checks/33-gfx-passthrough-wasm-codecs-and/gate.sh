#!/usr/bin/env bash
# Gate 33: GFX passthrough: WASM codecs and WebGL2 compositor. Run with `just gate`. Line types:
# tools/checks/gatelib.sh.
# - Gate 00 builds the WASM codecs with the web client (web.build), the release binaries, and runs
#   every Rust, web and e2e test, the new ones included (the e2e suite three times).
# - This gate adds required-test lists, the SWP vectors' named cases, the built module's checks,
#   and black-box checks of passthrough in `full` and in `lean`, with salsa-dev's probe as a
#   passthrough client that composes with salsa frame's model.
# - Its measures are the browser's (first frame, key to present, the client's CPU and frame time on
#   a 1080p Progressive office stream) and a lean session's server side (no display process, the
#   adapter's CPU and memory, the gateway's time per frame).
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test, web.unit
# and e2e checks; these lines stop them from being deleted, renamed or ignored.
check tests.required -- bash "$C0/require-rust-tests.sh" swp_passthrough_and_feedback_roundtrip \
  codecs_decode_like_salsa_frame codecs_progressive_split_decodes_like_one_decoder \
  codecs_refuse_what_salsa_frame_refuses lean_sessions_spawn_only_the_adapter rdp_class_config \
  egress_served_follows_the_table passthrough_primary_gets_the_display_stream \
  acks_follow_the_primary_and_salsa_frame acks_fall_back_when_the_passthrough_primary_resumes \
  presented_is_checked lean_session_ends_when_its_primary_leaves \
  rdp_sessions_refuse_rects ipc_channels_check_versions gfx_fixture_compositor_is_current \
  gfx_replay_writes_the_display_stream
check web.unit.required -- bash "$C/web-unit-required.sh"
check e2e.required -- bash "$C/e2e-required.sh"

# The new SWP values and messages have golden vectors (CHANNEL:Type), and their named cases.
check swp.vectors -- bash "$C0/vectors-cover.sh" --min-total 296 --min-invalid 161 \
  0:Open 0:Join 0:Resume 2:Presented
check swp.vector-cases -- bash "$C/vector-cases.sh"

# The WASM codecs as built and served, and passthrough black-box.
check pt.codecs -- bash "$C/codecs.sh"
check pt.open -- bash "$C/open.sh"
check pt.lean -- bash "$C/lean.sh"

# Performance on the reference machine. In Chromium: an rdp desktop over passthrough at 1024x768
# (first frame, key to present), and the client's cost on a 1920x1080 Progressive office stream,
# with the CPUs kept awake.
measure pt --timeout 900 -- bash "$C/pt-perf.sh"
metric pt pt_first_frame_p50 .first_frame_ms.p50 le 250 ms "T4: RDP first frame < 1.5 s (LAN, p50). RDP over V measures 67-79 ms (gate 26's rdp_first_frame_p50); passthrough replaces the encoder's first key frame with the page's first WASM decode and GL present. Expected about 100"
metric pt pt_first_frame_p95 .first_frame_ms.p95 le 500 ms "T4, as above"
metric pt pt_key_to_present_p50 .key_to_present_ms.p50 le 100 ms "none on the reference machine: T2's photons are the lab rig's; the shadow server polls at 30 fps; V's was 26.3 ms. Expected about 25"
metric pt pt_key_to_present_p95 .key_to_present_ms.p95 le 150 ms "none, as above"
metric pt pt_key_samples .key_to_present_ms.n ge 50 keys "keys measured over passthrough"
metric pt pt_client_cpu .client_cpu_pct le 150 % "T7: <= 60% of a core at 1080p60 on the reference laptop, tile-parallel; here the renderer processes, with SwiftShader's GPU process apart, on 32 whole-screen repaints a second. Expected about 71"
metric pt pt_frame_p50 .frame_ms.p50 le 16 ms "T7: decoder lag 0. A whole 1080p Progressive frame from FrameBegin to present, across the pool. Expected 6.6"
metric pt pt_frame_p95 .frame_ms.p95 le 33 ms "T7: decoder lag 0 at this target's ~30 fps. Expected 8"
metric pt pt_fps .fps ge 15 fps "presents a second on the office stream. Expected about 30"
metric pt pt_pool .pool ge 2 workers "T7: tile-parallel Progressive (S2). 3 on the reference machine"

# A lean session's server side on the same 1920x1080 Progressive office stream, with the probe as
# its passthrough client.
measure pt_lean --timeout 600 -- bash "$C/lean-office.sh"
metric pt_lean lean_display_processes .display_processes le 0 processes "D3: no server pixel work in lean: no salsa frame or salsa encode for the session"
metric pt_lean lean_adapter_cpu .adapter_cpu_pct le 12 % "T5: <= 3 vCPU per Gbps relayed, 12% of a core at this target's ~40 Mbps. Expected about 4 (gate 26's Planar adapter: 3)"
metric pt_lean lean_adapter_pss .adapter_pss_mb le 32 MB "T5: lean PSS <= 20 MB at p99. Expected about 12 (gate 26: 11.5)"
metric pt_lean lean_gateway_p50 .gateway_ms.p50 le 1.0 ms "T1: gateway-added p50 < 0.5 ms on the lab rig. Expected about 0.2"
metric pt_lean lean_gateway_p95 .gateway_ms.p95 le 4.0 ms "T1: gateway-added p99 < 2 ms on the lab rig"
metric pt_lean lean_unacked_max .unacked_max le 6 frames "D6: acks follow the primary's presents; the source slows to 30/(unacked+1) fps. Expected 1-2"
metric pt_lean lean_fps .fps ge 15 fps "GFX frames a second in the window. Expected about 30"
