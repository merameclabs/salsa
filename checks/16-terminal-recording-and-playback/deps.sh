#!/usr/bin/env bash
# Gate 16: where the format crate sits.
# - salsa-rec exists, depends on ring, and its normal dependency tree has no network, TLS, SSH,
#   terminal, TOML, SQLite or async-runtime crate, and no other Salsa crate.
# - The adapter, the edge and the salsa binary depend on it; the supervisor and the keys process
#   don't link it.
# - Cargo.lock still has one ring: the format seals with the one rustls already uses.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
meta=$(cargo metadata --format-version 1 --no-deps --locked)
jq -e '.packages[] | select(.name == "salsa-rec")' <<<"$meta" >/dev/null ||
  fail "the workspace has no crate named salsa-rec"
tree() { cargo tree --locked -p "$1" -e normal --prefix none --format '{p}' | awk '{ print $1 }' | sort -u; }
rec=$(tree salsa-rec)
grep -qxF ring <<<"$rec" || fail "salsa-rec doesn't depend on ring"
for bad in tokio hyper axum rustls tokio-rustls russh rusqlite libsqlite3-sys toml libghostty-vt postcard \
  salsa-ipc salsa-proto salsa-control salsa-edge salsa-adapter salsa-keys salsa-term salsa-supervisor salsa-dev; do
  if grep -qxF "$bad" <<<"$rec"; then fail "salsa-rec's dependency tree contains $bad"; fi
done
# Each tree is read whole before grep: `tree | grep -q` could exit at the match while sort still
# writes, and pipefail would count sort's SIGPIPE as the pipeline's status.
for crate in salsa-adapter salsa-edge salsa; do
  deps=$(tree "$crate")
  grep -qxF salsa-rec <<<"$deps" || fail "$crate doesn't depend on salsa-rec"
done
for crate in salsa-supervisor salsa-keys; do
  deps=$(tree "$crate")
  if grep -qxF salsa-rec <<<"$deps"; then fail "$crate's dependency tree contains salsa-rec"; fi
done
n=$(grep -c '^name = "ring"$' "$REPO_ROOT/Cargo.lock")
[[ $n == 1 ]] || fail "Cargo.lock has $n ring packages; want one"
echo "ok: salsa-rec depends on $(grep -v '^salsa-rec$' <<<"$rec" | tr '\n' ' ')"
