#!/usr/bin/env bash
# The fuzz targets' build and runs, for `just fuzz`, `just fuzz-cmin` and
# the gate's checks (checks/51-m1-hardening-fuzzing-kill-9/fuzz.sh). Run it in the dev
# shell, from anywhere.
#
#   fuzz.sh build                 the five binaries, in target/fuzz/<host triple>/release/
#   fuzz.sh check                 type-checks the five targets as build compiles them (cargo fuzz
#                                 check, the same flags and target directory), building nothing
#   fuzz.sh bin TARGET            prints TARGET's binary's path
#   fuzz.sh max-len TARGET        prints TARGET's -max_len
#   fuzz.sh flags TARGET DIR      prints the flags of every run of TARGET, artifacts going to DIR/
#   fuzz.sh run TARGET [SECONDS]  builds, then fuzzes TARGET (default 3600 s), new inputs going to
#                                 target/fuzz/corpus/TARGET, artifacts to artifacts/TARGET/
#   fuzz.sh cmin TARGET           merges target/fuzz/corpus/TARGET and the committed corpus into a
#                                 minimized corpus/TARGET that reaches every edge they reach: a set
#                                 cover of the edges of the inputs of at most a quarter of its
#                                 -max_len, then each larger input that reaches an edge those don't
set -euo pipefail

FUZZ_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$FUZZ_DIR/../.." && pwd)"
TARGETS=(swp vt rfb gfx rdpdr)

max_len() {
  case "$1" in
    swp) echo 131072 ;;
    vt) echo 65536 ;;
    rfb) echo 262144 ;;
    gfx) echo 524288 ;;
    rdpdr) echo 65536 ;;
    *) echo "fuzz.sh: no target $1 (one of ${TARGETS[*]})" >&2; return 2 ;;
  esac
}

bin() {
  local triple
  triple="$(rustc -vV | sed -n 's/^host: //p')"
  echo "$ROOT/target/fuzz/$triple/release/$1"
}

# Its own target directory keeps it apart from the workspace's builds (their lock, their
# RUSTFLAGS), and libghostty-vt is built ReleaseSafe there, so Zig's safety checks abort on a
# defect.
build() {
  cd "$ROOT"
  CARGO_BUILD_JOBS=2 LIBGHOSTTY_VT_SYS_OPTIMIZE=ReleaseSafe cargo fuzz build \
    --fuzz-dir crates/salsa-fuzz --sanitizer none --target-dir target/fuzz
}

# What build compiles, type-checked with the same flags (`--cfg fuzzing` among them) and build
# scripts (libFuzzer's, libghostty-vt's ReleaseSafe Zig build), but neither optimized nor linked:
# a few seconds after a change to a crate the targets use, where build takes 45 to 60.
# Incremental, as release builds aren't by default: rustc keeps each local crate's analysis in
# target/fuzz/<triple>/release/incremental, and a change to salsa-proto is checked in 0.85 s, not
# 2.6 (5.5 to 7 s, not 11 to 17, at a load of 8, as in a merge's run). It is a cache of the same
# compiler's work, as the dev profile's that clippy reads: it catches what it caught, and it
# changes no fingerprint of build's, which shares the build scripts.
check() {
  cd "$ROOT"
  CARGO_INCREMENTAL=1 CARGO_BUILD_JOBS=2 LIBGHOSTTY_VT_SYS_OPTIMIZE=ReleaseSafe cargo fuzz check \
    --fuzz-dir crates/salsa-fuzz --sanitizer none --target-dir target/fuzz
}

# The flags of every run, with an artifact directory of the run's own.
flags() {
  echo "-timeout=10 -rss_limit_mb=2048 -max_len=$(max_len "$1") -artifact_prefix=$2/"
}

case "${1:-}" in
  build) build ;;
  check) check ;;
  bin) max_len "$2" >/dev/null && bin "$2" ;;
  max-len) max_len "$2" ;;
  flags) flags "$2" "$3" ;;
  run)
    target="$2"
    seconds="${3:-3600}"
    max_len "$target" >/dev/null
    build
    cd "$ROOT"
    scratch="target/fuzz/corpus/$target"
    artifacts="crates/salsa-fuzz/artifacts/$target"
    mkdir -p "$scratch" "$artifacts"
    # The scratch directory first: libFuzzer writes new inputs to the first it is given.
    # shellcheck disable=SC2046
    exec "$(bin "$target")" $(flags "$target" "$artifacts") \
      -max_total_time="$seconds" -print_final_stats=1 \
      "$scratch" "crates/salsa-fuzz/corpus/$target" "crates/salsa-fuzz/regressions/$target"
    ;;
  cmin)
    target="$2"
    max_len "$target" >/dev/null
    build
    cd "$ROOT"
    scratch="target/fuzz/corpus/$target"
    mkdir -p "$scratch"
    fresh="$(mktemp -d "$ROOT/target/fuzz/cmin-$target.XXXXXX")"
    artifacts="$fresh.artifacts"
    small="$fresh.small"
    quarter=$(($(max_len "$target") / 4))
    large="$fresh.large"
    mkdir -p "$artifacts" "$small" "$large"
    # Every edge counts (not hit counts, which keep thousands of files), and each input is mutated
    # in turn, so cheap inputs make more runs a second: the small inputs' set cover first, then
    # the large inputs only for the edges it misses. (vt's 25 KiB inputs that sync every 2 bytes
    # ran it at 60 inputs a second; gfx's recordings are large by nature.)
    # One copy per directory: a file in both (libFuzzer names an input by its SHA-1) is the same.
    for dir in "crates/salsa-fuzz/corpus/$target" "$scratch"; do
      find "$dir" -type f -size -$((quarter + 1))c -exec cp -t "$small" {} +
      find "$dir" -type f -size +${quarter}c -exec cp -t "$large" {} +
    done
    # shellcheck disable=SC2046
    "$(bin "$target")" $(flags "$target" "$artifacts") -set_cover_merge=1 -use_counters=0 \
      "$fresh" "$small"
    # shellcheck disable=SC2046
    "$(bin "$target")" $(flags "$target" "$artifacts") -merge=1 -use_counters=0 "$fresh" "$large"
    rm -rf "crates/salsa-fuzz/corpus/$target" "$small" "$large"
    mv "$fresh" "crates/salsa-fuzz/corpus/$target"
    rmdir "$artifacts" 2>/dev/null || true
    echo "corpus/$target: $(find "crates/salsa-fuzz/corpus/$target" -type f | wc -l) files"
    ;;
  *)
    sed -n '2,16p' "$0" | sed 's/^# \{0,1\}//'
    exit 2
    ;;
esac
