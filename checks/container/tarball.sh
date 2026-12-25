#!/usr/bin/env bash
# container.tarball: the quick start's tarball from the release binary (tools/quick-start/bundle.sh),
# as an artifact that stands alone. It holds:
# - salsa/LICENSE, salsa/NOTICE and salsa/THIRD-PARTY-NOTICES, the repository's;
# - salsa/lib/, the libraries shipped beside the binary, and nothing else there than the two the
#   bundler names;
# - salsa/licences/README, which names the store path each of them was built as, its source and the
#   nixpkgs commit, and says the files' RUNPATH was changed;
# - salsa/licences/gcc-VERSION/, the repository's texts for that GCC, among them the whole GNU
#   General Public License, version 3, and the GCC Runtime Library Exception 3.1;
# and the script it installs with puts the notices and licences/ beside the binary.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
out="$GATE_TMP/quick-start"
"$REPO_ROOT/tools/quick-start/bundle.sh" --bin "$REPO_ROOT/target/release/salsa" --out "$out" >/dev/null ||
  fail "tools/quick-start/bundle.sh failed"
shopt -s nullglob
tarballs=("$out"/salsa-linux-*.tar.gz)
((${#tarballs[@]} == 1)) || fail "no one tarball in $out"
# All of it but the binary, which is most of its bytes and none of what is read here.
tar -xzf "${tarballs[0]}" -C "$out" --exclude=salsa/bin
t="$out/salsa"
for f in LICENSE NOTICE THIRD-PARTY-NOTICES; do
  cmp -s "$REPO_ROOT/$f" "$t/$f" || fail "the tarball's salsa/$f isn't the repository's"
done
libs=$(cd "$t/lib" && echo *)
[[ $libs == "libgcc_s.so.1 libstdc++.so.6" ]] || fail "salsa/lib holds $libs: name each one's licence (licences/libraries.toml) and say so here"
readme="$t/licences/README"
[[ -f $readme ]] || fail "the tarball has no salsa/licences/README"
grep -Eq '^  Built as: /nix/store/[0-9a-z]{32}-gcc-[0-9.]+-lib$' "$readme" || fail "salsa/licences/README names no GCC store path"
grep -Eq '^  Source: https://ftp\.gnu\.org/gnu/gcc/gcc-[0-9.]+/gcc-[0-9.]+\.tar\.xz$' "$readme" || fail "salsa/licences/README names no source for GCC"
commit=$(jq -r '.nodes[.nodes[.root].inputs.nixpkgs].locked.rev' "$REPO_ROOT/flake.lock")
grep -qF "github.com/NixOS/nixpkgs/tree/$commit/pkgs/development/compilers/gcc" "$readme" || fail "salsa/licences/README doesn't name flake.lock's nixpkgs commit ($commit)"
grep -qF 'RUNPATH' "$readme" || fail "salsa/licences/README doesn't say the libraries' RUNPATH was changed"
dirs=("$t"/licences/*/)
((${#dirs[@]} == 1)) || fail "salsa/licences has ${#dirs[@]} directories of texts, for one library"
name=$(basename "${dirs[0]}")
[[ $name == gcc-* ]] || fail "salsa/licences/$name isn't GCC's"
diff -r "$REPO_ROOT/licences/$name" "$t/licences/$name" >/dev/null || fail "salsa/licences/$name isn't the repository's licences/$name"
whole() { # FILE FIRST LAST: the text starts and ends as the licence does
  tr -s ' \n\t' ' ' <"$t/licences/$name/$1" | grep -qF "$2" || fail "salsa/licences/$name/$1 isn't $2"
  tr -s ' \n\t' ' ' <"$t/licences/$name/$1" | grep -qF "$3" || fail "salsa/licences/$name/$1 isn't the whole text (no \"$3\")"
}
whole COPYING3 'GNU GENERAL PUBLIC LICENSE Version 3, 29 June 2007' 'END OF TERMS AND CONDITIONS'
whole COPYING.RUNTIME 'GCC RUNTIME LIBRARY EXCEPTION Version 3.1, 31 March 2009' 'Target Code'
# The installer keeps them: what it moves into SALSA_HOME.
# shellcheck disable=SC2016  # the script's own text, as it is written
grep -qF '"$tmp/salsa/THIRD-PARTY-NOTICES" "$tmp/salsa/licences" "$SALSA_HOME/"' "$out/quick-start.sh" ||
  fail "quick-start.sh doesn't install THIRD-PARTY-NOTICES and licences/"
rm -rf "$out"
echo "ok: the tarball carries LICENSE, NOTICE, THIRD-PARTY-NOTICES and licences/$name, with its source named"
