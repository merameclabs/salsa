#!/usr/bin/env bash
# Gate 39: Display control and HiDPI. Run with `just gate`. Line types:
# tools/checks/gatelib.sh.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, the new ones
#   included (the e2e suite three times), the HiDPI tests in a Chromium forced to a device scale
#   factor of 2.
# - This gate adds required-test lists, the new golden vectors, DISP's crate and the dev shell's
#   resizable host (FreeRDP's shadow server on TigerVNC's Xvnc, with the DISP patch), and
#   black-box checks with the dev client: the size and scale at connect, a resize mid-session, one
#   change in flight under a burst, a host without DISP, and a vnc session.
# - Its measure times a resize, from the client's Resize to the first frame of its size, over
#   passthrough and over V.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored or skipped. They run in gate 00's
# rust.test, web.unit and e2e checks; these lines stop them from being deleted, renamed or ignored.
check tests.required -- bash "$C0/require-rust-tests.sh" desktop_resize_carries_an_even_width_a_height_and_a_scale \
  open_scale_is_a_percentage_from_100_to_500 \
  desktop_resize_reaches_a_persons_desktop_adapter_from_its_controller_alone \
  open_scale_reaches_a_persons_rdp_adapter_and_never_an_agents \
  rdp_connects_with_the_desktop_scale_and_its_device_scale \
  rdp_person_sessions_open_display_control_and_agents_and_the_probe_do_not \
  disp_keeps_one_change_in_flight_and_sends_the_newest_once_answered \
  disp_sends_nothing_the_desktop_already_is_or_the_host_already_refused \
  disp_monitor_layout_is_one_primary_monitor_fitted_to_the_hosts_caps \
  vnc_ignores_desktop_resize
check web.unit-required -- bash "$C/web-unit-required.sh"
check e2e.required -- bash "$C/e2e-required.sh"

# The new message has golden vectors (CHANNEL:Type), and the named cases: Resize and Open.scale.
check swp.vectors -- bash "$C0/vectors-cover.sh" 1:Resize
check swp.cases -- bash "$C/vector-cases.sh"

# DISP's crate (ironrdp-displaycontrol), the DISP patch and TigerVNC in the dev shell.
check resize.deps -- bash "$C/deps.sh"

# Black-box behaviour.
check resize.rdp -- bash "$C/resize.sh"

# Performance on the reference machine: from a Resize to the first frame of its size, over
# passthrough and over V, on the resizable testenv, every CPU kept awake.
measure resize --timeout 900 -- bash "$C/resize-perf.sh"
metric resize resize_pt_p50 .passthrough.p50 le 1500 ms "none in the plan; design 2.4's commit when the resize ends. From Resize sent to the first frame of its size over passthrough: the X screen's resize, the shadow server's next frame and reactivation, and a 1600x900 Planar frame. Not measured beforehand"
metric resize resize_pt_p95 .passthrough.p95 le 3000 ms "none, as above"
metric resize resize_v_p50 .v.p50 le 2000 ms "none, as above, plus salsa frame and a new OpenH264 stream's IDR"
metric resize resize_samples .samples ge 30 count "resizes timed over both runs, the first two of each left out"
