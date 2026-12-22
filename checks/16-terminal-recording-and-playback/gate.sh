#!/usr/bin/env bash
# Gate 16: Terminal recording, spool and playback. Run with `just gate`.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, this gate's included.
# - The earlier gates' checks run with recording on, so gate 01's and 02's flood and PSS limits, and
#   the open times, include the recorder.
# - This gate adds:
#   - required-test lists, the SWP vectors and the format crate's dependencies;
#   - black-box checks of capture, input redaction, tampering, kill -9 during writes, fail-closed
#     input through the dev stall, and the recordings API in both modes;
#   - spool throughput, durability latency and export speed.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"
DEV="$SALSA_DEV_BIN"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test and e2e
# checks; these lines stop them from being deleted, renamed or ignored. The last four are earlier
# gates' tests that recording changed.
check tests.required -- bash "$C0/require-rust-tests.sh" segments_seal_chain_and_verify \
  records_round_trip_every_kind torn_tails_are_not_tampering cast_export_follows_asciicast_v2 \
  jsonl_export_is_byte_exact recording_keys_wrap_and_open recorder_seals_writes_and_syncs \
  recorder_holds_records_while_stalled_and_drops_past_the_cap input_is_redacted_unless_echoed \
  a_release_follows_its_press \
  fail_closed_freezes_then_ends recordings_are_created_before_the_adapter \
  recordings_api_follows_access_rules config_recording_table supervisor_passes_the_recording_fd \
  terminal_sessions_are_recorded_and_verified \
  keys_service_answers_over_its_channel supervisor_spawns_and_reaps_adapters \
  supervisor_rejects_bad_requests config_rejects_unknown_keys
check e2e.required -- bash "$C/e2e-required.sh"

# The new close reason and notice kind have golden vectors.
check swp.vectors -- bash "$C/vectors.sh"

# The format crate stays small: no network, runtime, terminal or other Salsa crate.
check rec.deps -- bash "$C/deps.sh"

# Black-box behaviour, from the scripts beside this file.
check rec.capture -- bash "$C/capture.sh"
check rec.input -- bash "$C/input.sh"
check rec.tamper -- bash "$C/tamper.sh"
check rec.crash --timeout 600 -- bash "$C/crash.sh"
check rec.failclosed --timeout 600 -- bash "$C/failclosed.sh"
check rec.api -- bash "$C/api.sh"

# Performance on the reference machine: the spool keeps up with a flood, records become durable
# promptly, and a recording's cast is made quickly.
measure record --timeout 600 -- "$DEV" bench record --json
metric record recorded_mb_s .recorded_mb_s ge 40 MB/s "none for the spool; gates 01 and 02 hold a session's flood to ≥ 40 MB/s (expected about 143)"
metric record recorded_lost .lost_records le 0 records "no record dropped during a 64 MB flood"
metric record durable_p95 .durable_ms.p95 le 1000 ms "the recording RPO SLO (reliability-and-scale.md §6); none set for the local spool (expected about 260)"
metric record cast_mb_s .cast_mb_s ge 20 MB/s "none: playback starts promptly (expected over 100)"
