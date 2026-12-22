#!/usr/bin/env bash
# Gate 52: the packages' API reports. Each report is what
# `node web/scripts/api-report.mjs write PACKAGE_DIR` makes from tsc's declarations of the package's
# public entry; `check` makes it again into a scratch file and compares, so a change to the public
# surface that isn't in the committed report fails here, and shows in review when it is. Then the
# reports must declare the fixed public surface (api-surface.py).
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
here=$(dirname "$0")
gen=web/scripts/api-report.mjs
[[ -f $gen ]] || fail "$gen is missing"
for pkg in client elements; do
  report=web/packages/$pkg/api/$pkg.api.d.ts
  [[ -s $report ]] || fail "$report is missing or empty"
  head -n 1 "$report" | grep -qF "// The public API of @salsa/$pkg" ||
    fail "$report's first line isn't the generator's header"
  node "$gen" check "web/packages/$pkg" || fail "$report isn't current: run node $gen write web/packages/$pkg"
done
python3 -I "$here/api-surface.py"
echo "ok: both API reports are current and declare the public surface"
