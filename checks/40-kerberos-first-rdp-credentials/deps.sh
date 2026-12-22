#!/usr/bin/env bash
# Gate 40: Kerberos's crates and the dev shell's realm.
# - Cargo.lock has sspi 0.23.0, one copy, which salsa-adapter reaches through ironrdp-connector.
# - salsa-adapter's normal tree has no reqwest, hickory, openssl, native-tls or aws-lc-sys: the
#   adapter makes no network request of its own (the dialer dials; the KDC client speaks over the
#   socket it gets), and links no TLS or DNS stack but rustls.
# - flake.nix builds MIT krb5 with nix/krb5-kdc-as-rep-tag.patch (krb5Kdc) for SALSA_KDC_BIN, and
#   the shadow server with nix/freerdp-shadow-kerberos.patch fifth in freerdpShadowPatches,
#   and both patches exist.
# - $SALSA_KDC_BIN has krb5kdc, kdb5_util and kadmin.local; $SALSA_SHADOW_GFX_RESET's server has the
#   Kerberos patch: its winpr library holds the SALSA_SHADOW_KERBEROS variable's name.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
lock_version() { # NAME: the versions of NAME in Cargo.lock, one per line
  awk -v n="$1" '$0 == "name = \"" n "\"" { getline; gsub(/version = |"/, ""); print }' Cargo.lock
}
[[ $(lock_version sspi) == 0.23.0 ]] ||
  fail "Cargo.lock's sspi is '$(lock_version sspi | tr '\n' ' ')', want exactly 0.23.0"
tree() { cargo tree --locked -p "$1" -e normal --prefix none | awk '{print $1}' | sort -u; }
# Read the tree whole before searching it: a grep that stops early would break the pipe.
adapter=$(tree salsa-adapter) || fail "cargo tree -p salsa-adapter failed"
grep -qx sspi <<<"$adapter" || fail "sspi isn't in salsa-adapter's tree"
for name in reqwest hickory-resolver hickory-proto openssl openssl-sys native-tls aws-lc-sys aws-lc-rs; do
  if grep -qx "$name" <<<"$adapter"; then fail "$name is in salsa-adapter's normal tree"; fi
done

for p in nix/krb5-kdc-as-rep-tag.patch nix/freerdp-shadow-kerberos.patch; do
  [[ -f $p ]] || fail "$p is missing"
done
grep -q 'SALSA_SHADOW_KERBEROS' nix/freerdp-shadow-kerberos.patch ||
  fail "nix/freerdp-shadow-kerberos.patch doesn't gate on SALSA_SHADOW_KERBEROS"
grep -q 'enc_as_rep_part' nix/krb5-kdc-as-rep-tag.patch ||
  fail "nix/krb5-kdc-as-rep-tag.patch doesn't encode an AS-REP's part as EncASRepPart"
patches=$(awk '/freerdpShadowPatches = \[/ { on = 1; next } on && /\];/ { exit } on' flake.nix | grep -o 'nix/[a-z0-9-]*\.patch' | tr '\n' ' ')
[[ $patches == "nix/freerdp-shadow-gfx-reset.patch nix/freerdp-shadow-avc420.patch nix/freerdp-shadow-audio.patch nix/freerdp-shadow-disp.patch nix/freerdp-shadow-kerberos.patch "* ]] ||
  fail "flake.nix's freerdpShadowPatches is '$patches', want the gfx-reset, avc420, audio, disp and kerberos patches first, in that order"
grep -q 'krb5-kdc-as-rep-tag.patch' flake.nix || fail "flake.nix doesn't build krb5 with nix/krb5-kdc-as-rep-tag.patch"
grep -q 'SALSA_KDC_BIN' flake.nix || fail "flake.nix's dev shell doesn't set SALSA_KDC_BIN"

[[ -n ${SALSA_KDC_BIN:-} ]] || fail "SALSA_KDC_BIN isn't set: run inside nix develop"
for b in krb5kdc kdb5_util kadmin.local kinit; do
  [[ -x $SALSA_KDC_BIN/$b ]] || fail "\$SALSA_KDC_BIN/$b isn't an executable ($SALSA_KDC_BIN)"
done
[[ -n ${SALSA_SHADOW_GFX_RESET:-} && -x $SALSA_SHADOW_GFX_RESET ]] ||
  fail "SALSA_SHADOW_GFX_RESET isn't the patched shadow server: '${SALSA_SHADOW_GFX_RESET:-}'"
lib=$(find "$(dirname "$(dirname "$SALSA_SHADOW_GFX_RESET")")/lib" -name 'libwinpr3.so*' -type f | head -n 1)
[[ -n $lib ]] || fail "no libwinpr3 beside $SALSA_SHADOW_GFX_RESET"
grep -qa 'SALSA_SHADOW_KERBEROS' "$lib" || fail "$lib doesn't hold SALSA_SHADOW_KERBEROS: the Kerberos patch isn't built in"
echo ok
