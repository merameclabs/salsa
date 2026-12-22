#!/usr/bin/env bash
# Gate 26: the golden vectors hold the named cases: a valid case for each new display message, for
# the uncompressed and planar codecs, for Scancode and for Open.size, and the invalid cases for
# their ranges, each with its error code. `codec-unknown-codec` carries a codec that isn't 2 or 3:
# 63, since 4 is `clearcodec`. Rust (swp_golden_vectors) and TypeScript (vectors.test.ts) both run
# them.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
f=testdata/swp/vectors.json
[[ -f $f ]] || fail "$f is missing"
valid() { # NAME CHANNEL TYPE
  jq -e --arg n "$1" --argjson ch "$2" --arg ty "$3" '[.cases[] | select(.name == $n and .kind == "message"
    and .channel == $ch and .error == null and .message.type == $ty)] | length == 1' "$f" >/dev/null ||
    fail "no valid vector named $1 on channel $2 decoding to $3"
}
invalid() { # NAME CHANNEL CODE
  jq -e --arg n "$1" --argjson ch "$2" --arg e "$3" '[.cases[] | select(.name == $n and .kind == "message"
    and .channel == $ch and .error == $e)] | length == 1' "$f" >/dev/null ||
    fail "no vector named $1 on channel $2 with error $3"
}
holds() { # NAME JQ-FILTER-ON-MESSAGE WHAT
  jq -e --arg n "$1" "[.cases[] | select(.name == \$n) | .message | $2] | length == 1 and all" "$f" >/dev/null ||
    fail "$1 $3"
}

valid layout 16 Layout
valid delete-surface 16 DeleteSurface
valid map-surface-to-output 16 MapSurfaceToOutput
valid codec-uncompressed 16 Codec
valid codec-planar 16 Codec
valid scancode-down 1 Scancode
valid scancode-extended-up 1 Scancode
valid open-size 0 Open
holds layout '.width >= 1 and .height >= 1' "isn't a Layout with a size"
holds codec-uncompressed '.codec == 2 and ((.payload | length) == .width * .height * 8)' \
  "isn't codec 2 with width x height x 4 bytes of payload (hex)"
holds codec-planar '.codec == 3' "isn't codec 3"
holds scancode-down '.code >= 1 and .code <= 127 and .down == true' "isn't a make code pressed"
holds scancode-extended-up '.code >= 57345 and .code <= 57471 and .down == false' "isn't a prefixed key released"
holds open-size '(.size | length) == 2 and .size[0] % 2 == 0' "doesn't carry an even-width size"

for c in layout-zero-width:invalid_value layout-over-8192:invalid_value layout-missing-height:missing_field \
  delete-surface-zero:invalid_value map-surface-x-over-8191:invalid_value map-surface-missing-y:missing_field \
  codec-unknown-codec:invalid_value; do
  invalid "${c%%:*}" 16 "${c#*:}"
done
for c in scancode-zero:invalid_value scancode-over-7f:invalid_value scancode-prefix-e1:invalid_value \
  scancode-missing-down:missing_field; do
  invalid "${c%%:*}" 1 "${c#*:}"
done
for c in open-size-odd-width:invalid_value open-size-one-value:invalid_value open-size-under-200:invalid_value; do
  invalid "${c%%:*}" 0 "${c#*:}"
done
# Codec 2 is uncompressed and 3 planar, and 4 is clearcodec: the unknown codec's case carries 63,
# the largest number a one-byte varint holds, which stays unassigned.
jq -e '[.cases[] | select(.name == "codec-unknown-codec") | .hex | test("^03.*02013f")] | length == 1 and all' "$f" \
  >/dev/null || fail "codec-unknown-codec doesn't carry codec 63 (tag 2, length 1, value 0x3f)"
echo "ok: the rdp display, Scancode and Open.size vectors"
