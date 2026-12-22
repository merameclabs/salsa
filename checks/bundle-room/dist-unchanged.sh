#!/usr/bin/env bash
# bundle-room.dist.unchanged: web/package.json's `build` makes web/dist with
# web/scripts/build-dist.mjs, and running that step again on the code 00.web.build just built
# changes nothing in web/dist: no file written or removed, every mtime and inode as it was. That is
# what keeps a cargo build that embeds web/dist (salsa-web's build.rs) from compiling anything when
# the web code hasn't changed. It fails when the build goes back to emptying web/dist, or when its
# output stops being the same bytes each time. When it fails it has already rewritten web/dist, as
# `just web-build` would.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
cd "$REPO_ROOT/web"
step=$(jq -r '.scripts.build | split("&&") | map(gsub("^\\s+|\\s+$"; "")) | map(select(startswith("node scripts/build-dist.mjs "))) | .[]' package.json)
[[ -n $step && $step != *$'\n'* ]] ||
  fail "web/package.json's build has no single \`node scripts/build-dist.mjs CONFIG:DIR…\` step: $(jq -r .scripts.build package.json)"
[[ -f dist/app/index.html ]] || fail "web/dist/app/index.html isn't there: 00.web.build didn't build web/dist"
listing() { find dist -printf '%i %T@ %s %y %p\n' | sort -k5; }
before=$(listing)
out=$(bash -c "$step" 2>&1) || fail "\`$step\` exited non-zero: $(tail -20 <<<"$out")"
grep -qx 'web/dist: 0 files written, 0 removed, the rest unchanged' <<<"$out" ||
  fail "a second build of the same code changed web/dist: $(grep '^web/dist:' <<<"$out" || tail -5 <<<"$out")"
after=$(listing)
[[ $before == "$after" ]] ||
  fail "a second build of the same code changed web/dist's files (inode, mtime, size): $(diff <(echo "$before") <(echo "$after") | head -10 | tr '\n' ' ')"
echo "a second build of the same code wrote nothing to web/dist ($(wc -l <<<"$before") entries, each as it was)"
