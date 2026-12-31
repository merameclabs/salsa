#!/usr/bin/env bash
# Gate 28: the QUIC crates and where they may be.
# - The workspace names quinn and web-transport-quinn without default features, with exactly
#   these features: ring, and no other crypto provider.
# - Only salsa-edge and the dev tools' salsa-devkit depend on them (salsa-dev through salsa-devkit).
# - Neither is in the normal tree of the supervisor, the adapter, the keys process, salsa-frame,
#   salsa-encode or salsa-control: QUIC is the edge's.
# - aws-lc-rs is in no shipped crate's normal tree.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
cd "$REPO_ROOT"

python3 -I - Cargo.toml <<'PY'
import sys
import tomllib

deps = tomllib.load(open(sys.argv[1], "rb")).get("workspace", {}).get("dependencies", {})
want = {
    "quinn": ["runtime-tokio", "rustls-ring"],
    "web-transport-quinn": ["ring"],
}
for name, features in want.items():
    dep = deps.get(name)
    if not isinstance(dep, dict) or not isinstance(dep.get("version"), str):
        sys.exit(f"FAIL: [workspace.dependencies] {name} is {dep!r}, want a table with a version")
    if dep.get("default-features") is not False or sorted(dep.get("features", [])) != features:
        sys.exit(f"FAIL: [workspace.dependencies] {name} is {dep!r}; want default-features = false and features {features}")
    if any(k in dep for k in ("git", "path", "registry")):
        sys.exit(f"FAIL: [workspace.dependencies] {name} doesn't come from crates.io: {dep!r}")
PY

users=$(cargo metadata --format-version 1 --locked --no-deps |
  jq -r '.packages[] | select(any(.dependencies[]; .name == "quinn" or .name == "web-transport-quinn")) | .name' | sort -u)
[[ $users == $'salsa-devkit\nsalsa-edge' ]] ||
  fail "the workspace crates that name quinn or web-transport-quinn are '${users//$'\n'/, }'; want salsa-devkit and salsa-edge"

tree() { cargo tree --locked -p "$1" -e normal --prefix none --format '{p}' | awk '{ print $1 }' | sort -u; }
# Each tree is read whole first: inside `$(tree | grep || true)` a cargo tree that failed would
# read as "none found".
for crate in salsa-supervisor salsa-adapter salsa-keys salsa-frame salsa-encode salsa-control; do
  deps=$(tree "$crate")
  found=$(grep -xE 'quinn|quinn-proto|quinn-udp|web-transport-quinn|web-transport-proto' <<<"$deps" || true)
  [[ -z $found ]] || fail "$crate's tree has ${found//$'\n'/, }"
done
edge=$(tree salsa-edge)
{ grep -qx quinn <<<"$edge" && grep -qx web-transport-quinn <<<"$edge"; } ||
  fail "salsa-edge's tree lacks quinn or web-transport-quinn"
for crate in salsa salsa-dev salsa-devkit; do
  deps=$(tree "$crate")
  found=$(grep -xE 'aws-lc-rs|aws-lc-sys|aws-lc-fips-sys' <<<"$deps" || true)
  [[ -z $found ]] || fail "$crate's tree has ${found//$'\n'/, }: ring is the only crypto provider"
done
echo "ok: quinn and web-transport-quinn, on ring, in the edge and the dev tools alone"
