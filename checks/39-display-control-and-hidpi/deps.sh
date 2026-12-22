#!/usr/bin/env bash
# Gate 39: DISP's crate and the dev shell's resizable host.
# - The lock file has ironrdp-displaycontrol 0.10.0, one copy, and still one copy of each IronRDP
#   crate it shares with the rest (ironrdp-core, -pdu, -svc, -dvc).
# - It is in salsa-adapter's normal tree, and in no binary crate's that doesn't hold the adapter: the
#   edge's, the supervisor's, the keys process's, salsa-control's, salsa-frame's, salsa-encode's.
#   salsa-adapter names it in its own [dependencies].
# - flake.nix builds nix/freerdp-shadow-disp.patch fourth in freerdpShadowPatches, after gates 35's,
#   36's and 38's, and puts TigerVNC in the dev shell; Xvnc is on PATH.
# - $SALSA_SHADOW_GFX_RESET's shadow server has the patch: one of its libraries holds the
#   `salsa-disp:` lines' text.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
lock_version() { # NAME: the versions of NAME in Cargo.lock, one per line
  awk -v n="$1" '$0 == "name = \"" n "\"" { getline; gsub(/version = |"/, ""); print }' Cargo.lock
}
[[ $(lock_version ironrdp-displaycontrol) == 0.10.0 ]] ||
  fail "Cargo.lock's ironrdp-displaycontrol is '$(lock_version ironrdp-displaycontrol | tr '\n' ' ')', want exactly 0.10.0"
for name in ironrdp-core ironrdp-pdu ironrdp-svc ironrdp-dvc ironrdp-displaycontrol; do
  n=$(grep -c "^name = \"$name\"\$" Cargo.lock || true)
  [[ $n == 1 ]] || fail "Cargo.lock has $n packages named $name, want 1"
done
grep -Eq '^ironrdp-displaycontrol *=' crates/salsa-adapter/Cargo.toml ||
  fail "crates/salsa-adapter/Cargo.toml doesn't depend on ironrdp-displaycontrol directly"
tree() { cargo tree --locked -p "$1" -e normal --prefix none | awk '{print $1}' | sort -u; }
# Read each tree whole before searching it: a grep that stops early would break the pipe.
adapter=$(tree salsa-adapter) || fail "cargo tree -p salsa-adapter failed"
grep -qx ironrdp-displaycontrol <<<"$adapter" || fail "ironrdp-displaycontrol isn't in salsa-adapter's tree"
for bin in salsa-edge salsa-supervisor salsa-keys salsa-control salsa-frame salsa-encode; do
  other=$(tree "$bin") || fail "cargo tree -p $bin failed"
  if grep -qx ironrdp-displaycontrol <<<"$other"; then fail "ironrdp-displaycontrol is in $bin's tree"; fi
done
patches=$(awk '/freerdpShadowPatches = \[/ { on = 1; next } on && /\];/ { exit } on' flake.nix | grep -o 'nix/[a-z0-9-]*\.patch' | tr '\n' ' ')
[[ $patches == "nix/freerdp-shadow-gfx-reset.patch nix/freerdp-shadow-avc420.patch nix/freerdp-shadow-audio.patch nix/freerdp-shadow-disp.patch "* ]] ||
  fail "flake.nix's freerdpShadowPatches is '$patches', want the gfx-reset, avc420, audio and disp patches first, in that order"
grep -q 'pkgs.tigervnc' flake.nix || fail "flake.nix's dev shell has no pkgs.tigervnc"
command -v Xvnc >/dev/null || fail "Xvnc isn't on PATH: run the gate inside nix develop"
[[ -n ${SALSA_SHADOW_GFX_RESET:-} && -x $SALSA_SHADOW_GFX_RESET ]] ||
  fail "SALSA_SHADOW_GFX_RESET isn't the dev shell's patched shadow server: run the gate inside nix develop"
lib=$(dirname "$(dirname "$SALSA_SHADOW_GFX_RESET")")/lib
found=0
for f in "$lib"/libfreerdp-shadow*.so*; do
  [[ -f $f && ! -L $f ]] || continue
  if grep -aq 'salsa-disp: layout' "$f"; then found=1; fi
done
((found == 1)) || fail "the patched shadow server in $lib has no DISP channel: is nix/freerdp-shadow-disp.patch built?"
echo ok
