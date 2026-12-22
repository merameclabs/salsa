#!/usr/bin/env bash
# Gate 38: the audio crates and the dev shell's sound source.
# - The lock file has ironrdp-rdpsnd 0.11.0 and opus 0.4.0, one copy each, with one opusic-sys, and
#   still one ironrdp-core, ironrdp-pdu, ironrdp-svc and ironrdp-dvc.
# - Both are in salsa-adapter's normal tree, and in no binary crate's that doesn't hold the adapter:
#   the edge's, the supervisor's, the keys process's, salsa-control's, salsa-frame's, salsa-encode's.
#   (salsa-dev and salsa hold the adapter, so they have them.)
# - flake.nix builds nix/freerdp-shadow-audio.patch third in freerdpShadowPatches, after gates 35's
#   and 36's (gate 39's comes after it).
# - $SALSA_SHADOW_GFX_RESET's shadow server has the patch: its X11 subsystem library holds the onset
#   line's text.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
lock_version() { # NAME: the versions of NAME in Cargo.lock, one per line
  awk -v n="$1" '$0 == "name = \"" n "\"" { getline; gsub(/version = |"/, ""); print }' Cargo.lock
}
[[ $(lock_version ironrdp-rdpsnd) == 0.11.0 ]] ||
  fail "Cargo.lock's ironrdp-rdpsnd is '$(lock_version ironrdp-rdpsnd | tr '\n' ' ')', want exactly 0.11.0"
[[ $(lock_version opus) == 0.4.0 ]] || fail "Cargo.lock's opus is '$(lock_version opus | tr '\n' ' ')', want exactly 0.4.0"
for name in ironrdp-core ironrdp-pdu ironrdp-svc ironrdp-dvc opusic-sys; do
  n=$(grep -c "^name = \"$name\"\$" Cargo.lock || true)
  [[ $n == 1 ]] || fail "Cargo.lock has $n packages named $name, want 1"
done
tree() { cargo tree --locked -p "$1" -e normal --prefix none | awk '{print $1}' | sort -u; }
# Read each tree whole before searching it: a grep that stops early would break the pipe.
adapter=$(tree salsa-adapter) || fail "cargo tree -p salsa-adapter failed"
for crate in ironrdp-rdpsnd opus; do
  grep -qx "$crate" <<<"$adapter" || fail "$crate isn't in salsa-adapter's tree"
done
for bin in salsa-edge salsa-supervisor salsa-keys salsa-control salsa-frame salsa-encode; do
  other=$(tree "$bin") || fail "cargo tree -p $bin failed"
  for crate in ironrdp-rdpsnd opus; do
    if grep -qx "$crate" <<<"$other"; then fail "$crate is in $bin's tree"; fi
  done
done
patches=$(awk '/freerdpShadowPatches = \[/ { on = 1; next } on && /\];/ { exit } on' flake.nix | grep -o 'nix/[a-z0-9-]*\.patch' | tr '\n' ' ')
# Gate 39's patch is a fourth after these three (its own deps check names the whole list), so this
# checks that they come first, in this order.
[[ $patches == "nix/freerdp-shadow-gfx-reset.patch nix/freerdp-shadow-avc420.patch nix/freerdp-shadow-audio.patch "* ]] ||
  fail "flake.nix's freerdpShadowPatches is '$patches', want the gfx-reset, avc420 and audio patches first, in that order"
[[ -n ${SALSA_SHADOW_GFX_RESET:-} && -x $SALSA_SHADOW_GFX_RESET ]] ||
  fail "SALSA_SHADOW_GFX_RESET isn't the dev shell's patched shadow server: run the gate inside nix develop"
lib=$(dirname "$(dirname "$SALSA_SHADOW_GFX_RESET")")/lib
found=0
for f in "$lib"/libfreerdp-shadow-subsystem3.so*; do
  [[ -f $f && ! -L $f ]] || continue
  if grep -aq 'salsa-audio: onset at' "$f"; then found=1; fi
done
((found == 1)) || fail "the patched shadow server in $lib has no audio source: is nix/freerdp-shadow-audio.patch built?"
echo ok
