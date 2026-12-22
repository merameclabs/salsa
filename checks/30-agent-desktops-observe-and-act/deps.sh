#!/usr/bin/env bash
# Gate 30: salsa frame encodes observations as PNG with the workspace's png crate, and the lock file
# has no lossy image library but jpeg-encoder, which is salsa frame's own dependency for its stills.
# A lossy observation under max_bytes is gate 48's.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
grep -qE '^png *=' crates/salsa-frame/Cargo.toml || fail "crates/salsa-frame/Cargo.toml doesn't depend on png"
frame=$(cargo tree --locked -p salsa-frame -e normal --prefix none | awk '{print $1}' | sort -u) ||
  fail "cargo tree -p salsa-frame failed"
grep -qx 'png' <<<"$frame" || fail "png isn't in salsa-frame's tree"
for name in image mozjpeg mozjpeg-sys turbojpeg webp libwebp-sys; do
  n=$(grep -c "^name = \"$name\"\$" Cargo.lock || true)
  [[ $n == 0 ]] || fail "Cargo.lock has $name: observations are sent as lossless PNG only"
done
n=$(grep -c '^name = "jpeg-encoder"$' Cargo.lock || true)
if [[ $n != 0 ]]; then
  [[ $n == 1 ]] || fail "Cargo.lock has $n packages named jpeg-encoder, want at most 1"
  users=$(cargo tree --locked -i jpeg-encoder -e normal --depth 1 --prefix none | awk 'NR > 1 {print $1}' | sort -u) ||
    fail "cargo tree -i jpeg-encoder failed"
  [[ $users == salsa-frame ]] || fail "jpeg-encoder is a dependency of ${users//$'\n'/, }, not of salsa-frame alone (for its stills)"
fi
n=$(grep -c '^name = "png"$' Cargo.lock || true)
[[ $n == 1 ]] || fail "Cargo.lock has $n packages named png, want 1"
echo ok
