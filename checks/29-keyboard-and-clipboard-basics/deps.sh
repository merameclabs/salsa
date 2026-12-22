#!/usr/bin/env bash
# Gate 29: CLIPRDR's crate is the adapter's alone, and the dev shell has xclip.
# - crates/salsa-adapter/Cargo.toml pins ironrdp-cliprdr at =0.9.0, and no other manifest names it.
# - It is in salsa-adapter's normal tree and in no other binary crate's that doesn't hold the
#   adapter: the supervisor's, the keys process's, salsa-control's, salsa-frame's, salsa-encode's.
# - The lock file still has one ironrdp-core, one ironrdp-pdu and one ironrdp-svc.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
grep -qE '^ironrdp-cliprdr *= *"=0\.9\.0"' crates/salsa-adapter/Cargo.toml ||
  fail "crates/salsa-adapter/Cargo.toml doesn't pin ironrdp-cliprdr = \"=0.9.0\""
others=$(grep -l 'ironrdp-cliprdr' Cargo.toml crates/*/Cargo.toml | grep -v '^crates/salsa-adapter/Cargo.toml$' || true)
[[ -z $others ]] || fail "ironrdp-cliprdr is named outside salsa-adapter: $others"
tree() { cargo tree --locked -p "$1" -e normal --prefix none | awk '{print $1}' | sort -u; }
# Read each tree whole before searching it: a grep that stops early would break the pipe.
adapter=$(tree salsa-adapter) || fail "cargo tree -p salsa-adapter failed"
grep -qx 'ironrdp-cliprdr' <<<"$adapter" || fail "ironrdp-cliprdr isn't in salsa-adapter's tree"
for crate in salsa-supervisor salsa-keys salsa-control salsa-frame salsa-encode; do
  other=$(tree "$crate") || fail "cargo tree -p $crate failed"
  if grep -qx 'ironrdp-cliprdr' <<<"$other"; then fail "ironrdp-cliprdr is in $crate's tree"; fi
done
for name in ironrdp-core ironrdp-pdu ironrdp-svc ironrdp-cliprdr; do
  n=$(grep -c "^name = \"$name\"\$" Cargo.lock || true)
  [[ $n == 1 ]] || fail "Cargo.lock has $n packages named $name, want 1"
done
command -v xclip >/dev/null || fail "xclip isn't on PATH: flake.nix's dev shell must provide it"
echo ok
