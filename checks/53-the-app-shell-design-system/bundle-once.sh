#!/usr/bin/env bash
# Gate 53: no module is in two of the app's chunks (`check bundle.once`).
#
# The app's own build never has a module twice. A package's dist file is built alone, though, so
# what two of them share is in both unless the build says otherwise: the app carried the three
# list elements twice (4.3 kB of app_js_kb), then ui.ts (2.2 kB) and Vite's preload helper
# (1.3 kB, from one dynamic import in @salsa/client's bundle), and only `just bundle-size` said
# so. This is its `--json` on the build as it is (web/scripts/bundle-size.mjs opens each dist
# file into its sources): a module that costs over 0.5 kB a second time fails, with its chunks.
# Under that it is a bundler's helper, which a file built alone has.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
# A module that has to stay in two chunks: its id as the tool prints it, and why, in a comment.
STAYS='[]'
cd "$REPO_ROOT"
# A size over its limit (the tool's exit 1, with its JSON) is 53.bundle's to fail, not this line's.
out=$(node web/scripts/bundle-size.mjs --json) || [[ $(jq -r '.ok' <<<"$out" 2>/dev/null) == false ]] ||
  fail "node web/scripts/bundle-size.mjs --json failed"
jq -e '(.twice | type) == "array" and (.parts.app_js_kb.modules | length) >= 1' <<<"$out" >/dev/null ||
  fail "just bundle-size --json has no list of the modules in two chunks, or no module of app_js_kb"
twice=$(jq -r --argjson stays "$STAYS" '
  .twice[] | select(.extra > 500 and (.id as $id | $stays | index($id) | not))
  | "  \(.id): \(.extra) bytes (gzip -9) more than once, in \([.copies[] | .chunk + (if .via then " by " + .via else "" end)] | join(", "))"' <<<"$out")
[[ -z $twice ]] || fail "app_js_kb carries a module of over 0.5 kB in two chunks (just bundle-size shows each copy):
$twice
Carry it once: a package's dist file takes what it shares with the file beside it from that file
(web/scripts/build-package.mjs, \`beside\`), and a bundle with no dynamic import needs no preload helper."
echo "ok: no module of over 0.5 kB is in two of the app's chunks ($(jq -r '.parts.app_js_kb.modules | length' <<<"$out") modules, $(jq -r '.twice | length' <<<"$out") in two)"
