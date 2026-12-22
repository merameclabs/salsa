#!/usr/bin/env bash
# Gate 10: control stays out of the supervisor and the adapter. Their normal dependency trees have
# neither salsa-control nor SQLite.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
meta=$(cargo metadata --format-version 1 --no-deps --locked)
jq -e '.packages[] | select(.name == "salsa-control")' <<<"$meta" >/dev/null ||
  fail "the workspace has no crate named salsa-control"
for crate in salsa-supervisor salsa-adapter; do
  tree=$(cargo tree --locked -p "$crate" -e normal --prefix none --format '{p}' | awk '{ print $1 }' | sort -u)
  for bad in salsa-control rusqlite libsqlite3-sys; do
    if grep -qxF "$bad" <<<"$tree"; then fail "$crate's dependency tree contains $bad"; fi
  done
done
echo ok
