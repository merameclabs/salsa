#!/usr/bin/env bash
# Gate 52: the bundles' sizes (`budget bundle`), gzip -9 of what 00.web.build left: @salsa/client's
# dist (its JavaScript, and its two WebAssembly modules), @salsa/elements' dist, and the
# WebAssembly Salsa's page loads. Prints {"client_js_kb", "client_wasm_kb", "elements_js_kb",
# "page_wasm_kb"}, in kB of 1,000 bytes. The sizes don't vary from run to run, so the limits are
# budgets, not headroom over noise.
#
# Salsa's page is the web application's: its WebAssembly is in the client's assets
# (web/dist/app/assets/client-HASH/). The old page's JavaScript (`page_js_kb`, of web/dist/assets)
# went with the page; the app's JavaScript has gate 53's budgets.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
gz() { # FILE... → the sum of their gzip -9 sizes, in bytes
  local total=0 f
  for f in "$@"; do total=$((total + $(gzip -9 -c "$f" | wc -c))); done
  echo "$total"
}
cd "$REPO_ROOT/web"
shopt -s nullglob
client_js=(packages/client/dist/*.js)
client_wasm=(packages/client/dist/*.wasm)
elements_js=(packages/elements/dist/*.js)
page_wasm=(dist/app/assets/client-*/*.wasm)
((${#client_js[@]} >= 5)) || fail "packages/client/dist holds ${#client_js[@]} .js files (00.web.build makes them)"
((${#client_wasm[@]} == 2)) || fail "packages/client/dist holds ${#client_wasm[@]} .wasm files, not 2"
((${#elements_js[@]} >= 1)) || fail "packages/elements/dist holds no .js file"
((${#page_wasm[@]} == 2)) || fail "web/dist/app/assets/client-*/ holds ${#page_wasm[@]} .wasm files, not 2"
# In the line's log: where to see the same sizes, and what a change did to them, before a check run.
echo "just bundle-size: these sizes against their limits, and each package's largest modules, in seconds; --against origin/main: the files and modules that grew or shrank since" >&2
jq -n --argjson cj "$(gz "${client_js[@]}")" --argjson cw "$(gz "${client_wasm[@]}")" \
  --argjson ej "$(gz "${elements_js[@]}")" --argjson pw "$(gz "${page_wasm[@]}")" \
  '{client_js_kb: ($cj / 1000), client_wasm_kb: ($cw / 1000), elements_js_kb: ($ej / 1000),
    page_wasm_kb: ($pw / 1000)}'
