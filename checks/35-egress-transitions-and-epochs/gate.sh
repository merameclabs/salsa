#!/usr/bin/env bash
# Gate 35: egress transitions and Epochs. Run with `just gate`. Line types: tools/checks/gatelib.sh.
# - Gate 00 builds everything and runs every Rust, web and e2e test, the new ones included (the e2e
#   suite three times).
# - This gate adds required-test lists, the SWP vector's named case, and black-box checks:
#   - the probe's in-channel reset on the patched and the stock shadow server;
#   - the return of a full primary to passthrough at a forced Epoch, the budget and the fallback;
#   - D6's acks around a stopped salsa frame.
# - Its measure: how long an Epoch and a return take, at 1080p.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test, web.unit
# and e2e checks; these lines stop them from being deleted, renamed or ignored.
check tests.required -- bash "$C0/require-rust-tests.sh" swp_epoch_reset_roundtrip \
  ipc_new_epoch_roundtrip ipc_channels_check_versions readvertise_follows_an_in_channel_reset \
  confirm_without_a_reset_carries_on acks_around_a_reset_keep_the_windows_rules \
  an_unasked_reset_starts_an_epoch a_primary_on_v_returns_at_the_next_epoch \
  only_the_opener_asking_for_passthrough_returns forced_epochs_keep_the_budget \
  forced_epochs_wait_for_an_idle_moment a_refused_epoch_leaves_the_primary_on_v \
  display_seq_counts_across_epochs_within_a_stream acks_run_ahead_of_salsa_frame_within_its_second \
  acks_follow_the_primary_and_salsa_frame hidden_primary_never_paces_full
check web.unit.required -- bash "$C/web-unit-required.sh"
check e2e.required -- bash "$C/e2e-required.sh"

# The Epoch's new reason has a golden vector (CHANNEL:Type), and its named case.
check swp.vectors -- bash "$C0/vectors-cover.sh" --min-total 310 --min-invalid 166 16:Epoch
check swp.vector-cases -- bash "$C/vector-cases.sh"

# Black-box: the probe's re-advertise on a host that resets and one that doesn't; a full primary
# back on passthrough at a forced Epoch, the budget, a V opener, and a host that doesn't reset; and
# the acks around a stopped salsa frame.
check probe.epoch -- bash "$C/probe-epoch.sh"
check pt.returns -- bash "$C/returns.sh"
check pt.frame_lag -- bash "$C/frame-lag.sh"

# Performance on the reference machine: 8 returns on a 1920x1080 Progressive desktop of the patched
# shadow server, with the CPUs kept awake.
measure pt_epoch --timeout 600 -- bash "$C/epoch-perf.sh"
metric pt_epoch epoch_reset_p50 .reset_ms.p50 le 100 ms "none in docs/PLAN.md; an Epoch should cost about one of the host's frames. From NewEpoch to the new epoch's first FrameEnd at the hub; the shadow server's own part is 5-14 ms at 1080p. Expected about 20"
metric pt_epoch epoch_reset_p95 .reset_ms.p95 le 250 ms "none in docs/PLAN.md, as above"
metric pt_epoch epoch_return_p50 .return_ms.p50 le 500 ms "R2: a quick return to passthrough. From visible to the first passthrough picture: V first, then the forced Epoch at once (the probe gives no input). Expected about 100"
metric pt_epoch epoch_samples .return_ms.n ge 8 samples "returns measured, one a session"
