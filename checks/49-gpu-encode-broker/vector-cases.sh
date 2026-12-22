#!/usr/bin/env bash
# Gate 49: the golden vectors hold VideoConfig's tag 6, `color`: a valid case with bt601-limited, an
# invalid one with an unknown colour, and the existing video-config case as it was (no color:
# bt709-full). Rust (swp_golden_vectors) and TypeScript (vectors.test.ts) both run them.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
f=testdata/swp/vectors.json
[[ -f $f ]] || fail "$f is missing"
jq -e '[.cases[] | select(.name == "video-config-bt601-limited" and .kind == "message" and .channel == 17
    and .error == null and .message.type == "VideoConfig" and .message.color == "bt601-limited")] | length == 1' \
  "$f" >/dev/null || fail "no valid vector video-config-bt601-limited on channel 17 with color bt601-limited"
jq -e '[.cases[] | select(.name == "video-config-bad-color" and .kind == "message" and .channel == 17
    and .error == "invalid_value")] | length == 1' "$f" >/dev/null ||
  fail "no vector video-config-bad-color on channel 17 with error invalid_value"
# Tag 6 is in the valid case's bytes: 0x06 then the length-prefixed "bt601-limited" (hex of the string).
jq -e --arg s "$(printf 'bt601-limited' | od -An -tx1 | tr -d ' \n')" \
  '[.cases[] | select(.name == "video-config-bt601-limited") | .hex | contains($s)] == [true]' "$f" >/dev/null ||
  fail "video-config-bt601-limited's bytes don't hold the string bt601-limited"
jq -e '[.cases[] | select(.name == "video-config") | .message | has("color") | not] == [true]' "$f" >/dev/null ||
  fail "the existing video-config case now carries a color: bt709-full must stay implicit"
echo ok
