#!/usr/bin/env bash
# Gate 47: the WebSocket transport's crates and the dev shell's stand-ins.
# - salsa-adapter's normal tree has tokio-tungstenite (the client handshake) and webpki-roots (the
#   web PKI's roots, built in: the adapter's sandbox reads no file), and still no reqwest, hickory,
#   openssl, native-tls or aws-lc: the dialer dials, and rustls is the only TLS stack.
# - flake.nix's dev shell names python3Packages.websockify (E2B's desktops) and websocat (E2B's SSH
#   recipe), and both run; salsa-dev has `testenv wsproxy`.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
tree() { cargo tree --locked -p "$1" -e normal --prefix none | awk '{print $1}' | sort -u; }
# Read the tree whole before searching it: a grep that stops early would break the pipe.
adapter=$(tree salsa-adapter) || fail "cargo tree -p salsa-adapter failed"
for name in tokio-tungstenite webpki-roots; do
  grep -qx "$name" <<<"$adapter" || fail "$name isn't in salsa-adapter's normal tree"
done
for name in reqwest hickory-resolver hickory-proto openssl openssl-sys native-tls aws-lc-sys aws-lc-rs; do
  if grep -qx "$name" <<<"$adapter"; then fail "$name is in salsa-adapter's normal tree"; fi
done
grep -q 'python3Packages.websockify' flake.nix || fail "flake.nix's dev shell doesn't name python3Packages.websockify"
grep -q 'websocat' flake.nix || fail "flake.nix's dev shell doesn't name websocat"
command -v websockify >/dev/null || fail "websockify isn't on PATH: run inside nix develop"
websockify --help >/dev/null 2>&1 || fail "websockify --help failed"
websocat --version >/dev/null 2>&1 || fail "websocat --version failed"
DEV=${SALSA_DEV_BIN:-$REPO_ROOT/target/release/salsa-dev}
"$DEV" testenv wsproxy --help >/dev/null 2>&1 || fail "salsa-dev has no testenv wsproxy"
echo "ok: the adapter links tokio-tungstenite and webpki-roots, on rustls alone; websockify, websocat and testenv wsproxy run"
