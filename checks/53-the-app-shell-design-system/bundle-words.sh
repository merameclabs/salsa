#!/usr/bin/env bash
# Gate 53: the app's build leaves the elements' default words out (`check bundle.words`).
#
# Each of @salsa/elements' four tables of English words (AGENT_MESSAGES and the lists') is
# `typeof __SALSA_ELEMENTS_WORDS__ > "u" || __SALSA_ELEMENTS_WORDS__ ? {…} : {}` in the package's
# dist, so an embedder's page has them. Salsa's app sets every word itself, and its build defines
# the constant `false` (web/vite.app.config.ts), which the minifier folds away with the words. A
# chunk that still names it carries them: the define was dropped, or its name changed on one side.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
cd "$REPO_ROOT/web" 2>/dev/null || fail "no web/"
shopt -s nullglob
js=(dist/app/assets/*.js)
((${#js[@]} >= 1)) || fail "web/dist/app/assets holds no .js file (00.web.build makes it)"
grep -q '__SALSA_ELEMENTS_WORDS__' packages/elements/dist/salsa-elements.js packages/elements/dist/salsa-lists.js ||
  fail "@salsa/elements' dist doesn't name __SALSA_ELEMENTS_WORDS__: rename it here and in web/vite.app.config.ts, or remove this line with the switch"
mapfile -t left < <(grep -l '__SALSA_ELEMENTS_WORDS__' "${js[@]}" || true)
((${#left[@]} == 0)) || fail "the app's chunks ${left[*]} still carry the elements' English words (__SALSA_ELEMENTS_WORDS__ isn't folded): web/vite.app.config.ts's define has to set it false"
echo "the app's chunks carry none of the elements' default words" >&2
