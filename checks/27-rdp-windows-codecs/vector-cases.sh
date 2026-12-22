#!/usr/bin/env bash
# Gate 27: the golden vectors hold the named cases: a valid case for each new display message and
# for the clearcodec, progressive and alpha codecs, and the invalid cases for their ranges, each
# with its error code. `codec-unknown-codec` carries codec 63 and `display-unknown-type` is type
# 63: 4 and 10 are assigned. Rust (swp_golden_vectors) and TypeScript (vectors.test.ts) both run
# them.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
f=testdata/swp/vectors.json
[[ -f $f ]] || fail "$f is missing"
valid() { # NAME TYPE
  jq -e --arg n "$1" --arg ty "$2" '[.cases[] | select(.name == $n and .kind == "message"
    and .channel == 16 and .error == null and .message.type == $ty)] | length == 1' "$f" >/dev/null ||
    fail "no valid vector named $1 on channel 16 decoding to $2"
}
invalid() { # NAME CODE
  jq -e --arg n "$1" --arg e "$2" '[.cases[] | select(.name == $n and .kind == "message"
    and .channel == 16 and .error == $e)] | length == 1' "$f" >/dev/null ||
    fail "no vector named $1 on channel 16 with error $2"
}
holds() { # NAME JQ-FILTER-ON-MESSAGE WHAT
  jq -e --arg n "$1" "[.cases[] | select(.name == \$n) | .message | $2] | length == 1 and all" "$f" >/dev/null ||
    fail "$1 $3"
}

valid solid-fill SolidFill
valid surface-to-cache SurfaceToCache
valid cache-to-surface CacheToSurface
valid evict-cache EvictCache
valid codec-clearcodec Codec
valid codec-progressive Codec
valid codec-alpha Codec
holds solid-fill '(.color | test("^[0-9a-f]{6}$")) and (.rects | length) == 8 and .surface >= 1' \
  "isn't a SolidFill with a 3-byte colour (hex) and two rects"
holds surface-to-cache '.slot >= 1 and .slot <= 25600 and (.rect | length) == 4 and .surface >= 1' \
  "isn't a SurfaceToCache with a slot of 1-25600 and a rect"
holds cache-to-surface '.slot >= 1 and .slot <= 25600 and (.points | length) == 4 and .surface >= 1' \
  "isn't a CacheToSurface with a slot and two points"
holds evict-cache '.slot >= 1 and .slot <= 25600' "isn't an EvictCache with a slot of 1-25600"
holds codec-clearcodec '.codec == 4' "isn't codec 4"
holds codec-progressive '.codec == 5 and .x == 0 and .y == 0' "isn't codec 5 at (0, 0)"
holds codec-alpha '.codec == 6' "isn't codec 6"

for c in solid-fill-color-two-bytes:invalid_value solid-fill-rects-three-values:invalid_value \
  solid-fill-zero-width:invalid_value solid-fill-missing-rects:missing_field \
  surface-to-cache-slot-zero:invalid_value surface-to-cache-slot-over-25600:invalid_value \
  surface-to-cache-missing-rect:missing_field cache-to-surface-slot-zero:invalid_value \
  cache-to-surface-points-odd:invalid_value evict-cache-slot-zero:invalid_value \
  evict-cache-missing-slot:missing_field codec-unknown-codec:invalid_value \
  display-unknown-type:unknown_message_type; do
  invalid "${c%%:*}" "${c#*:}"
done
# Codecs 4-6 and types 10-13 are assigned now: the two unknown cases use 63, the largest number a
# one-byte varint holds (tag 2, length 1, value 0x3f; and the type itself).
jq -e '[.cases[] | select(.name == "codec-unknown-codec") | .hex | test("^03.*02013f")] | length == 1 and all' "$f" \
  >/dev/null || fail "codec-unknown-codec doesn't carry codec 63 (tag 2, length 1, value 0x3f)"
jq -e '[.cases[] | select(.name == "display-unknown-type") | .hex | test("^3f")] | length == 1 and all' "$f" \
  >/dev/null || fail "display-unknown-type isn't type 63 (its first byte 0x3f)"
echo "ok: the fill, cache and codec vectors"
