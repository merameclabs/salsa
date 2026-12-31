#!/usr/bin/env bash
# Shared quality rule: no test is ignored, skipped or focused. A test that can't pass is a bug or
# a design issue to raise, not something to hide.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
if [[ -d crates ]] && grep -rnE '#\[ignore' --include='*.rs' crates/; then
  fail "#[ignore] found under crates/"
fi
ts_dirs=()
# web/packages and web/examples hold the client package, its elements and the example hosts;
# web/app, with its .tsx files, the web application; web/scripts, the build's scripts, whose
# tests `npm test` runs too (and two .test.mjs files that gate lines run).
for d in web/src web/tests web/packages web/examples web/app web/scripts; do [[ -d $d ]] && ts_dirs+=("$d"); done
if ((${#ts_dirs[@]})); then
  if grep -rnE '\b(test|it|describe)(\.describe)?\.(skip|fixme|only|todo)\(' --include='*.ts' --include='*.tsx' --include='*.mjs' --exclude-dir=node_modules --exclude-dir=dist "${ts_dirs[@]}"; then
    fail "skipped, focused or todo tests found under web/"
  fi
  if grep -rnE '\{[^}]*\b(skip|only|todo)[[:space:]]*:[[:space:]]*true' --include='*.test.ts' --include='*.test.tsx' --include='*.test.mjs' --exclude-dir=node_modules --exclude-dir=dist "${ts_dirs[@]}"; then
    fail "node:test options skip, only or todo found under web/"
  fi
fi
echo ok
