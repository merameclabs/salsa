#!/usr/bin/env bash
# Gate 14: where the keys crate sits.
# - salsa-keys' normal dependency tree has no network, TLS, SSH protocol, terminal, TOML or SQLite
#   crate, and it depends on ssh-key.
# - The edge, the adapter and the supervisor don't link salsa-keys: only the keys process signs.
# - Cargo.lock has one ssh-key: the version russh pins.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
meta=$(cargo metadata --format-version 1 --no-deps --locked)
jq -e '.packages[] | select(.name == "salsa-keys")' <<<"$meta" >/dev/null ||
  fail "the workspace has no crate named salsa-keys"
tree() { cargo tree --locked -p "$1" -e normal --prefix none --format '{p}' | awk '{ print $1 }' | sort -u; }
keys=$(tree salsa-keys)
for bad in hyper axum rustls tokio-rustls russh rusqlite libsqlite3-sys salsa-control salsa-edge salsa-adapter \
  salsa-term libghostty-vt toml webauthn-rs; do
  if grep -qxF "$bad" <<<"$keys"; then fail "salsa-keys' dependency tree contains $bad"; fi
done
grep -qxF ssh-key <<<"$keys" || fail "salsa-keys doesn't depend on ssh-key"
for crate in salsa-edge salsa-adapter salsa-supervisor; do
  # Read whole first: in a pipeline, a cargo tree that failed would read as "not there".
  deps=$(tree "$crate")
  if grep -qxF salsa-keys <<<"$deps"; then fail "$crate's dependency tree contains salsa-keys"; fi
done
n=$(grep -c '^name = "ssh-key"$' Cargo.lock)
[[ $n == 1 ]] || fail "Cargo.lock has $n ssh-key packages; want one, the =0.7.0-rc.11 that russh pins"
grep -A1 '^name = "ssh-key"$' Cargo.lock | grep -qxF 'version = "0.7.0-rc.11"' ||
  fail "Cargo.lock's ssh-key isn't 0.7.0-rc.11: $(grep -A1 '^name = "ssh-key"$' Cargo.lock | tail -n 1)"
echo ok
