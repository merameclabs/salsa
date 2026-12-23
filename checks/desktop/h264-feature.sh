#!/usr/bin/env bash
# Salsa's own H.264 (OpenH264 from source: `salsa encode`'s second encoder, `salsa frame`'s
# decoder) is a cargo feature, `h264`, that no build Salsa ships has. From the manifests and the
# build scripts, with no build:
# - `salsa` and `salsa-client` as built by default depend on no OpenH264, and `salsa` on libaom;
# - `--features h264` brings OpenH264 in, so the feature is the switch;
# - `just release`, the quick-start bundle, the container image and its workflow name no feature.
set -euo pipefail
cd "$REPO_ROOT"
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
tree() { # ARGS: the crates a build of them compiles in (no dev-dependencies)
  cargo tree --locked -e normal,build --prefix none "$@" | cut -d' ' -f1 | sort -u
}
for p in salsa salsa-client; do
  deps=$(tree -p "$p") || fail "cargo tree -p $p failed"
  if grep -Eq '^openh264(-sys2)?$' <<<"$deps"; then
    fail "$p depends on OpenH264 by default: $(cargo tree --locked -e normal,build -p "$p" -i openh264-sys2 | head -8)"
  fi
done
grep -qx 'libaom-sys' <<<"$(tree -p salsa)" || fail "salsa doesn't depend on libaom-sys: its video is AV1"
with=$(tree -p salsa --features h264) || fail "cargo tree -p salsa --features h264 failed"
grep -qx 'openh264-sys2' <<<"$with" || fail "salsa --features h264 doesn't depend on openh264-sys2: the feature isn't the switch"

release=$(awk '/^release:/ {on = 1} on && /^$/ {exit} on' justfile)
grep -q 'cargo build --release --locked -p salsa$' <<<"$release" || fail "just release doesn't build with \`cargo build --release --locked -p salsa\`: $release"
! grep -q -- '--features' <<<"$release" || fail "just release names a feature: $release"
for f in tools/quick-start/bundle.sh tools/container/image.py .github/workflows/image.yml; do
  [[ -f $f ]] || fail "$f is gone: say here how that build is made"
  ! grep -n -- '--features\|h264' "$f" || fail "$f names a cargo feature or h264"
done
echo "ok: no OpenH264 in salsa or salsa-client by default, libaom in salsa, and the shipped builds name no feature"
