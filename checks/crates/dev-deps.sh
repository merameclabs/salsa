#!/usr/bin/env bash
# salsa-dev depends on salsa-edge. A dev-dependency on salsa-dev from a crate in salsa-dev's own
# tree is a cycle cargo allows, and it costs each edit in that crate: salsa-dev is compiled again
# before the crate's tests can start, and those tests link a second copy of the crate. When
# salsa-edge, salsa-keys and salsa-adapter had one, an edit in the edge waited on salsa-dev in
# `00.rust.clippy` and `00.tests.list`. Their tests take what they need from salsa-devkit, which
# salsa-dev re-exports and which never depends on the edge.
#
# - No workspace crate in salsa-dev's normal tree has a dependency of any kind on salsa-dev.
# - salsa-devkit's tree, its dev-dependencies too, has no salsa-edge and no salsa-dev.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
cd "$REPO_ROOT"
meta=$(cargo metadata --format-version 1 --no-deps --locked)
jq -e '.packages[] | select(.name == "salsa-devkit")' <<<"$meta" >/dev/null ||
  fail "the workspace has no crate named salsa-devkit"
tree() { cargo tree --locked -p "$1" "${@:2}" --prefix none --format '{p}' | awk '{ print $1 }' | sort -u; }
dev_tree=$(tree salsa-dev -e normal)
members=$(jq -r '.packages[].name' <<<"$meta")
n=0
for crate in $members; do
  [[ $crate == salsa-dev ]] && continue
  grep -qxF "$crate" <<<"$dev_tree" || continue
  n=$((n + 1))
  kinds=$(jq -r --arg c "$crate" \
    '.packages[] | select(.name == $c) | .dependencies[] | select(.name == "salsa-dev") | (.kind // "normal")' <<<"$meta")
  [[ -z $kinds ]] ||
    fail "$crate depends on salsa-dev ($kinds), which depends on $crate: take what its tests need from salsa-devkit (re-exported by salsa-dev; move a module there if it needs no edge)"
done
[[ $n -gt 2 ]] || fail "salsa-dev's tree has $n workspace crates; the check reads the wrong tree"
kit=$(tree salsa-devkit -e normal,dev)
for bad in salsa-edge salsa-dev; do
  if grep -qxF "$bad" <<<"$kit"; then fail "salsa-devkit's tree contains $bad: salsa-devkit's lib.rs says why it mustn't"; fi
done
echo "ok: none of the $n workspace crates salsa-dev is built from depends on it; salsa-devkit's tree has no edge"
