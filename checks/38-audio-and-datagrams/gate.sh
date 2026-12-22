#!/usr/bin/env bash
# Gate 38: Audio and datagrams. Run with `just gate`. Line types:
# tools/checks/gatelib.sh.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, the new ones
#   included (the e2e suite three times).
# - This gate adds required-test lists, the new golden vectors, the audio crates and the dev shell's
#   sound source, and black-box checks with the dev client: an RDP desktop's sound from the patched
#   shadow server over WSS and WebTransport, with RED and a lossy link; the slots
#   that get it; the page's delay reaching the adapter; and the pointer's datagrams, against the
#   vnc testenv's X pointer.
# - Its measure plays tone bursts into an rdp testenv and times them from the shadow server's onset
#   line to the page's worklet, in Chromium, over both transports, with the bitrate and the
#   adapter's CPU.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored or skipped. They run in gate 00's
# rust.test, web.unit and e2e checks; these lines stop them from being deleted, renamed or ignored.
check tests.required -- bash "$C0/require-rust-tests.sh" opus_frame_carries_one_packet_and_its_red_copy \
  attachments_ask_for_opus_audio pointer_seq_is_optional_and_never_zero \
  audio_delay_carries_milliseconds_to_2000 datagrams_hold_exactly_one_whole_frame \
  pointer_datagrams_pass_only_newer_motion_with_the_held_buttons \
  client_datagrams_other_than_pointer_motion_close_with_4000 audio_reaches_only_the_slots_that_asked \
  audio_rides_datagrams_with_red_over_webtransport_and_the_stream_over_wss \
  audio_delay_from_the_controller_alone_reaches_the_adapter \
  rdp_person_sessions_join_rdpsnd_and_agents_and_the_probe_do_not \
  rdpsnd_advertises_pcm_48k_then_44k_stereo_first rdpsnd_plays_a_wave_that_comes_before_any_training \
  rdp_audio_is_20_ms_opus_frames_in_order_with_the_tail_flushed rdp_wave_confirm_adds_the_page_delay \
  vnc_ignores_audio_delay
check web.unit-required -- bash "$C/web-unit-required.sh"
check e2e.required -- bash "$C/e2e-required.sh"

# The new messages have golden vectors (CHANNEL:Type), and the named cases: OpusFrame, `audio` on
# the attachments, Pointer's seq and AudioDelay.
check swp.vectors -- bash "$C0/vectors-cover.sh" 7:OpusFrame 2:AudioDelay
check swp.cases -- bash "$C/vector-cases.sh"

# The audio crates (ironrdp-rdpsnd, opus) and the dev shell's sound source.
check audio.deps -- bash "$C/deps.sh"

# Black-box behaviour.
check audio.rdp -- bash "$C/audio.sh"
check dgram.pointer -- bash "$C/pointer.sh"

# Performance on the reference machine: tone bursts from the host's onset to the page's worklet, in
# Chromium, over WebTransport and WSS, then a steady tone's underruns, bitrate and adapter CPU,
# every CPU kept awake.
measure audio --timeout 900 -- bash "$C/audio-perf.sh"
metric audio audio_wt_latency_p50 .webtransport.latency_ms.p50 le 200 ms "none in the plan; the vision's feels local. From the host's onset to the worklet's over WebTransport. Expected about 100: the shadow server's 50 ms blocks, 20 ms frames and the 40 ms floor"
metric audio audio_wt_latency_p95 .webtransport.latency_ms.p95 le 300 ms "none, as above"
metric audio audio_wss_latency_p50 .wss.latency_ms.p50 le 250 ms "none; the design's deeper buffer on WSS, its floor 80 ms. Expected about 140"
metric audio audio_latency_samples .webtransport.latency_ms.n ge 15 onsets "onsets paired over WebTransport, the first three left out"
metric audio audio_wss_latency_samples .wss.latency_ms.n ge 15 onsets "onsets paired over WSS, the first three left out"
metric audio audio_underruns .webtransport.underruns le 2 count "a steady 10 s tone over WebTransport; the jitter buffer trims headless Chromium's slow audio clock"
metric audio audio_kbps .webtransport.kbps le 300 kbps "T6: bandwidth. Opus at 96 kbit/s, twice with RED. Expected about 200; Guacamole sends 16-bit PCM, 1,411 kbit/s"
metric audio audio_adapter_cpu .adapter_cpu_pct le 5 % "T5: <= 3 vCPU per Gbps relayed; audio is about 0.2 Mbit/s. Every CPU awake. Expected about 1.5: Opus at 0.37%, resampling and RDPSND"
