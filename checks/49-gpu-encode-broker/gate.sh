#!/usr/bin/env bash
# Gate 49: GPU encode broker. Run with `just gate`. Line types:
# tools/checks/gatelib.sh.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, the new ones
#   included (desktop-broker.spec.ts on the e2e setup's `broker` server, three times).
# - The reference machine has no GPU, so every automated line runs the broker with its software
#   stand-in (`[gpu] backend = "software"`, --dev only): the process, its sandbox, attaching and
#   every fallback to salsa encode, both rungs, the budget, the colour, and the tools. NVENC itself
#   is proven on an NVIDIA L4 in the AWS lab: by `salsa gpu check` and S9's runner, whose committed
#   record s9.record checks.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored or skipped. They run in gate 00's
# rust.test, web.unit and e2e checks; these lines stop them from being deleted, renamed or ignored.
check tests.required -- bash "$C0/require-rust-tests.sh" \
  video_config_color_is_tag_6_and_defaults_to_bt709_full \
  broker_messages_roundtrip encode_config_carries_its_color spawn_asks_for_the_gpu \
  streams_run_on_any_backend salsa_encode_says_bt709_full \
  surfaces_come_in_fixed_classes a_surface_is_zeroed_whenever_it_is_taken_from_the_pool \
  software_backend_converts_with_bt601_limited_range scaled_rungs_upload_the_mean_of_each_block \
  a_session_is_served_as_salsa_encode_serves_it a_busy_session_doesnt_hold_another \
  shutdown_detaches_one_session_and_the_broker_goes_on a_bad_memfd_detaches_its_session_alone \
  a_panicking_session_detaches_alone \
  attach_refuses_a_session_it_already_has nvenc_config_is_high_cabac_cbr_with_a_one_frame_vbv \
  nvenc_needs_libcuda_in_its_driver_dir \
  people_desktops_attach_to_the_broker_until_it_is_full a_refused_attach_gets_its_own_salsa_encode \
  kill_detaches_a_broker_session a_detached_session_is_reported_exited \
  a_broker_that_exits_ends_its_sessions_alone privileged_broker_runs_as_the_compartments_user \
  an_unavailable_broker_is_logged_with_its_reason_though_it_exits_at_once \
  a_detached_session_is_reported_as_such_though_the_broker_exits_at_once \
  config_gpu_table broker_rungs_count_no_encode_units \
  broker_profile_is_contained_with_the_driver_rules
check web.unit.required -- bash "$C/web-unit-required.sh"
check e2e.required -- bash "$C/e2e-required.sh"

# VideoConfig's tag 6 has golden vectors, a valid and an invalid case.
check swp.vectors -- bash "$C0/vectors-cover.sh" --min-total 372 --min-invalid 199 17:VideoConfig
check swp.vector-cases -- bash "$C/vector-cases.sh"

# Black-box behaviour on the reference machine, from the scripts beside this gate.
check broker.processes -- bash "$C/processes.sh"
check broker.sessions -- bash "$C/sessions.sh"
check broker.unavailable -- bash "$C/unavailable.sh"
check broker.rungs -- bash "$C/rungs.sh"
check gpu.tools -- bash "$C/tools.sh"
# S9's record from the L4: its shape, its commit and its floors.
check s9.record -- python3 -I "$C/record.py"

# Performance on the reference machine: V through the software stand-in, with gate 25's
# @video-perf test.
# The GPU's own numbers (T2v + 8 ms, T5v) are S9's, measured on L4 and in the record above.
measure broker --timeout 900 -- bash "$C/perf.sh"
metric broker broker_first_frame_p50 .first_frame_ms.p50 le 500 ms "T4: first frame < 0.5 s at p50 (gate 25 holds V to it); through the broker"
metric broker broker_v_added_p50 .v_added_ms le 20 ms "T2v: software V <= passthrough + 20 ms at p50 (the stand-in is software; the GPU broker's + 8 ms is S9's, on L4)"
metric broker broker_text_psnr_min .text_luma_psnr_db.min ge 42 dB "T8: V text legibility on the corpus, through the BT.601 limited-range path"
