#!/usr/bin/env bash
# Gate 39: the named golden vectors: `scale` on Open, and channel 1's Resize. Rust and TypeScript
# both run every vector; this stops one from being dropped.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
f=testdata/swp/vectors.json
valid() { # NAME CHANNEL TYPE JQ: a valid message case on CHANNEL whose message satisfies JQ
  jq -e --arg n "$1" --argjson ch "$2" --arg t "$3" "[.cases[] | select(.name == \$n)] | length == 1
    and (.[0] | .kind == \"message\" and .channel == \$ch and .message.type == \$t and (has(\"error\") | not)
      and (.message | $4))" "$f" >/dev/null ||
    fail "$f has no valid channel-$2 $3 case named $1 with $4"
}
invalid() { # NAME CHANNEL ERROR
  jq -e --arg n "$1" --argjson ch "$2" --arg e "$3" '[.cases[] | select(.name == $n)] | length == 1
    and (.[0] | .kind == "message" and .channel == $ch and .error == $e)' "$f" >/dev/null ||
    fail "$f has no channel-$2 case named $1 with error $3"
}
valid open-scale 0 Open '.target == "dev-rdp" and .size == [2560, 1600] and .scale == 200'
invalid open-scale-under-100 0 invalid_value
invalid open-scale-over-500 0 invalid_value
valid resize 1 Resize '.width == 1600 and .height == 900 and .scale == 150'
invalid resize-odd-width 1 invalid_value
invalid resize-height-under-200 1 invalid_value
invalid resize-scale-over-500 1 invalid_value
invalid resize-missing-scale 1 missing_field
echo ok
