#!/usr/bin/env bash
# Gate 36: the golden vectors hold these named cases, a Codec of each new codec (7 avc420, 8 avc444,
# 9 avc444v2); gate 24's zstd-raw case is still valid, and its unknown codec (63) still invalid.
# Rust (swp_golden_vectors) and TypeScript (vectors.test.ts) both run them.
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

valid codec-avc420 16 Codec
holds codec-avc420 '.codec == 7' "isn't codec 7"
valid codec-avc444 16 Codec
holds codec-avc444 '.codec == 8' "isn't codec 8"
valid codec-avc444v2 16 Codec
holds codec-avc444v2 '.codec == 9' "isn't codec 9"
# Gate 24's: unchanged.
valid codec-zstd-raw 16 Codec
invalid codec-unknown-codec 16 invalid_value
echo "ok: the avc codecs' named vectors"
