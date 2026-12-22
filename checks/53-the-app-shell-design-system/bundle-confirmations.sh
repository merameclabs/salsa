#!/usr/bin/env bash
# Gate 53: the app's build leaves `<salsa-confirmations>` out (`check bundle.confirmations`).
#
# @salsa/elements/lists defines the tag unless `__SALSA_ELEMENTS_CONFIRMATIONS__` is false, which
# the package's dist leaves to the page's bundler. Salsa's app never shows the element (its inbox
# is web/app/src/confirms/), and its build defines the constant `false` (web/vite.app.config.ts),
# so the bundler drops the element's code. A chunk that still names the constant or the tag
# carries it: the define was dropped, or its name changed on one side.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
cd "$REPO_ROOT/web" 2>/dev/null || fail "no web/"
shopt -s nullglob
js=(dist/app/assets/*.js)
((${#js[@]} >= 1)) || fail "web/dist/app/assets holds no .js file (00.web.build makes it)"
grep -q '__SALSA_ELEMENTS_CONFIRMATIONS__' packages/elements/dist/salsa-lists.js ||
  fail "@salsa/elements' dist doesn't name __SALSA_ELEMENTS_CONFIRMATIONS__: rename it here and in web/vite.app.config.ts, or remove this line with the switch"
grep -q 'salsa-confirmations' packages/elements/dist/salsa-lists.js ||
  fail "@salsa/elements/lists' dist doesn't define <salsa-confirmations> any more: an embedder's page has lost it"
mapfile -t left < <(grep -l -e '__SALSA_ELEMENTS_CONFIRMATIONS__' -e 'salsa-confirmations' "${js[@]}" || true)
((${#left[@]} == 0)) || fail "the app's chunks ${left[*]} still carry <salsa-confirmations>: web/vite.app.config.ts's define has to set __SALSA_ELEMENTS_CONFIRMATIONS__ false"
echo "the app's chunks carry no <salsa-confirmations>" >&2
