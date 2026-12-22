#!/usr/bin/env bash
# Gate 00: the dev shell provides the pinned toolchain and the tools that gates rely on.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}

[[ -f rust-toolchain.toml ]] || fail "rust-toolchain.toml is missing"
[[ -f web/package.json ]] || fail "web/package.json is missing"
want=$(sed -nE 's/^channel *= *"([^"]+)".*/\1/p' rust-toolchain.toml)
[[ -n $want ]] || fail "rust-toolchain.toml has no channel"
have=$(rustc --version | awk '{ print $2 }')
[[ $have == "$want" ]] || fail "rustc is $have but rust-toolchain.toml pins $want"
[[ -d "$(rustc --print sysroot)/lib/rustlib/wasm32-unknown-unknown" ]] ||
  fail "the wasm32-unknown-unknown target isn't installed"
[[ $(node --version) == v24.* ]] || fail "node is $(node --version); want 24.x"
for tool in cargo-nextest cargo-deny just jq websocat curl python3 sshd ssh-keygen; do
  command -v "$tool" >/dev/null || fail "$tool isn't on PATH"
done

pinned=$(jq -r '.devDependencies["@playwright/test"] // empty' web/package.json)
[[ $pinned =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] ||
  fail "web/package.json must pin @playwright/test to an exact version (got '$pinned')"
if [[ -n ${PLAYWRIGHT_BROWSERS_PATH:-} ]]; then
  [[ -d $PLAYWRIGHT_BROWSERS_PATH ]] || fail "PLAYWRIGHT_BROWSERS_PATH isn't a directory"
  [[ $pinned == "${SALSA_PLAYWRIGHT_VERSION:-unset}" ]] ||
    fail "@playwright/test $pinned differs from nixpkgs playwright-driver ${SALSA_PLAYWRIGHT_VERSION:-unset}"
elif [[ -n ${SALSA_CHROMIUM:-} ]]; then
  [[ -x $SALSA_CHROMIUM ]] || fail "SALSA_CHROMIUM isn't executable"
else
  fail "the dev shell must set PLAYWRIGHT_BROWSERS_PATH (preferred) or SALSA_CHROMIUM (fallback)"
fi
echo ok
