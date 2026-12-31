#!/usr/bin/env bash
# Gate 21: where Cedar sits. salsa-control depends on cedar-policy, without its default features;
# the adapter's, the supervisor's and the keys process's normal dependency trees don't contain it
# (control decides; the compartments that parse target bytes or hold keys don't).
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
meta=$(cargo metadata --format-version 1 --no-deps --locked)
dep=$(jq -c '.packages[] | select(.name == "salsa-control") | .dependencies[] | select(.name == "cedar-policy" and .kind == null)' <<<"$meta")
[[ -n $dep ]] || fail "salsa-control doesn't depend on cedar-policy"
jq -e '.uses_default_features == false' <<<"$dep" >/dev/null ||
  fail "salsa-control takes cedar-policy with its default features: $dep"
tree() { cargo tree --locked -p "$1" -e normal --prefix none --format '{p}' | awk '{ print $1 }' | sort -u; }
for crate in salsa-adapter salsa-supervisor salsa-keys; do
  # Read whole first: in a pipeline, a cargo tree that failed would read as "no Cedar".
  deps=$(tree "$crate")
  if grep -qE '^cedar-policy' <<<"$deps"; then fail "$crate's dependency tree contains Cedar"; fi
done
grep -A1 '^name = "cedar-policy"$' Cargo.lock | grep -qE '^version = "4\.' ||
  fail "Cargo.lock's cedar-policy isn't a 4.x: $(grep -A1 '^name = "cedar-policy"$' Cargo.lock | tail -n 1)"
echo ok
