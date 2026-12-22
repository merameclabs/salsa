#!/usr/bin/env bash
# Gate 09: the supervisor parses nothing. Its crate's normal dependencies are within the allowed
# list, and its normal dependency tree has no network, TLS, TOML, SSH or terminal crate. The
# supervisor applies the tree-wide sandbox, so salsa-sandbox is on the list, and seccompiler and
# landlock may be in its tree.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
meta=$(cargo metadata --format-version 1 --no-deps --locked)
jq -e '.packages[] | select(.name == "salsa-supervisor")' <<<"$meta" >/dev/null ||
  fail "the workspace has no crate named salsa-supervisor"
deps=$(jq -r '.packages[] | select(.name == "salsa-supervisor") | .dependencies[] | select(.kind == null) | .name' <<<"$meta")
allowed=" anyhow command-fds libc nix rustix salsa-ipc salsa-sandbox serde_json thiserror tokio tokio-seqpacket tracing "
for d in $deps; do
  [[ $allowed == *" $d "* ]] || fail "salsa-supervisor depends on $d, which the allowed list doesn't have"
done
tree=$(cargo tree --locked -p salsa-supervisor -e normal --prefix none --format '{p}' | awk '{ print $1 }' | sort -u)
for bad in axum hyper rustls tokio-rustls rcgen toml russh salsa-proto salsa-term salsa-edge salsa-adapter \
  libghostty-vt; do
  if grep -qxF "$bad" <<<"$tree"; then fail "salsa-supervisor's dependency tree contains $bad"; fi
done
echo "ok: salsa-supervisor depends on $(tr '\n' ' ' <<<"$deps")"
