#!/usr/bin/env bash
# Builds Salsa with its own H.264 (the cargo feature `h264`: OpenH264 from source, which no shipped
# build has) into target/h264, beside the build that ships:
#   target/h264/release/salsa and target/h264/release/salsa-dev
#
# - The checks of what only that build does run against it: an RDP host's AVC decoded by `salsa
#   frame` (`[rdp] h264_decoder`, gate 36 and the e2e tests on the `video` server), and the Rust
#   tests of the H.264 encoder and decoder (checks/36-h-264-passthrough-and-the/rust-h264.sh).
# - They are deep checks: a second release build is minutes that no change waits for, so a run of
#   every check has them (`just gate --all`), and a change that edits one of them.
# - A target directory of its own: features are in a crate's hash, but the two `salsa` binaries
#   would be one file in target/release.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
cargo build --release --locked --target-dir target/h264 \
  --features salsa/h264,salsa-dev/h264 -p salsa -p salsa-dev
echo "ok: target/h264/release/salsa and salsa-dev"
