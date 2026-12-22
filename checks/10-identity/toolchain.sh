#!/usr/bin/env bash
# Gate 10: the dev shell provides the test IdP, Dex 2.45 (nixpkgs dex-oidc), and its web templates.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
command -v dex >/dev/null || fail "dex isn't on PATH (the dev shell adds pkgs.dex-oidc)"
v=$(dex version 2>&1 | sed -nE 's/^Dex Version: v?([0-9.]+).*/\1/p')
[[ $v == 2.45.* ]] || fail "dex reports version '${v:-nothing}'; want 2.45.x"
[[ -n ${SALSA_DEX_WEB:-} && -d $SALSA_DEX_WEB/templates ]] ||
  fail "SALSA_DEX_WEB ('${SALSA_DEX_WEB:-}') isn't Dex's web directory with templates/"
echo "ok: dex $v"
