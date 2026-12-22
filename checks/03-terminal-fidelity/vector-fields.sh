#!/usr/bin/env bash
# Gate 03: the golden vectors cover the terminal fidelity fields of existing messages: a valid
# Open with theme and cell_px, and a valid Diff with gap.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
f=testdata/swp/vectors.json
[[ -f $f ]] || fail "$f is missing"
jq -e '[.cases[] | select(.kind == "message" and .channel == 0 and .error == null
  and .message.type? == "Open" and (.message.theme | length) == 19
  and (.message.cell_px | length) == 2)] | length > 0' "$f" >/dev/null ||
  fail "no valid Open vector with a 19-value theme and a 2-value cell_px"
jq -e '[.cases[] | select(.kind == "message" and .channel == 3 and .error == null
  and .message.type? == "Diff" and (.message.gap | length) == 2)] | length > 0' "$f" >/dev/null ||
  fail "no valid Diff vector with a 2-value gap"
echo "ok: Open carries theme and cell_px, and Diff carries gap"
