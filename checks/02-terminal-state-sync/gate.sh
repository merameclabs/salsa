#!/usr/bin/env bash
# Gate 02: terminal state sync. Run with `just gate`.
# Gate 00 builds the release binaries and runs every Rust and e2e test; this gate adds
# black-box checks, required-test lists and performance limits.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
DEV="$REPO_ROOT/target/release/salsa-dev"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$DEV"

check toolchain.zig -- bash -c 'zig version | grep -Eq "^0\.15\."'
check tests.required -- bash "$C0/require-rust-tests.sh" term_diff_differential_corpus \
  term_diff_differential_random term_diff_only_restricted_subset \
  term_scroll_fills_client_scrollback term_scroll_skips_beyond_cap \
  term_input_not_queued_behind_output term_ctrl_c_under_flood term_burst_end_pacing \
  term_backpressure_pacing term_late_join_full_diff term_resume_from_acked_seq \
  term_resume_falls_back_to_full term_geometry_epoch term_session_lingers_then_exits \
  term_controller_close_ends_session term_viewer_close_detaches_only_viewer
check e2e.required -- bash "$C/e2e-required.sh"
check swp.vectors -- bash "$C0/vectors-cover.sh" --min-total 43 --min-invalid 13 \
  0:Opened 0:Join 0:Joined 0:Resume 0:Resumed 3:Diff 3:Ack 3:Key 3:Paste
check term.fixtures -- bash "$C/fixtures.sh"
check term.restricted-output -- bash "$C/restricted-output.sh"

measure bench --timeout 1200 -- "$DEV" bench term --json
metric bench echo_p50 .echo_ms.p50 le 3.0 ms "T3: RTT + 2 ms"
metric bench echo_p95 .echo_ms.p95 le 6.0 ms "T3"
metric bench ctrl_c_p95 .ctrl_c_ms.p95 le 1000 ms "Ctrl-C works under floods"
metric bench flood_client_mb .flood.client_mb le 3.0 MB "Diff bytes to one 80×24 viewer in 5 s of yes"
metric bench flood_ingest .flood_mb_s ge 40 MB/s "64 MB of base64 through the engine"
metric bench divergence .divergent_cells le 0 cells "S4: zero divergence"
metric bench adapter_pss .adapter_pss_mb le 25 MB "200×60 with full scrollback"

measure browser --timeout 900 -- bash "$C/browser-perf.sh"
metric browser longest_task .longest_task_ms le 100 ms "main thread during a 5 s flood"

