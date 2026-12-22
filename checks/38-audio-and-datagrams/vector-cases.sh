#!/usr/bin/env bash
# Gate 38: the named golden vectors: channel 7's OpusFrame, `audio` on Open, Join and Resume,
# Pointer's seq, and channel 2's AudioDelay. Rust and TypeScript both run every vector; this stops
# one from being dropped.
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
valid opus-frame 7 OpusFrame '.seq == 1 and .opus == "fc0102" and (has("red") | not)'
valid opus-frame-red 7 OpusFrame '.seq == 2 and .opus == "fc0304" and .red == "fc0102"'
invalid opus-frame-seq-zero 7 invalid_value
invalid opus-frame-empty-opus 7 invalid_value
invalid opus-frame-opus-too-long 7 invalid_value
invalid opus-frame-missing-opus 7 missing_field
valid open-audio-opus 0 Open '.target == "dev-rdp" and .audio == "opus"'
valid join-audio-opus 0 Join '.audio == "opus"'
valid resume-audio-opus 0 Resume '.audio == "opus"'
invalid open-audio-unknown 0 invalid_value
valid pointer-seq 1 Pointer '.x == 10 and .y == 20 and .buttons == 0 and .seq == 7 and (has("wheel") | not)'
invalid pointer-seq-zero 1 invalid_value
valid audio-delay 2 AudioDelay '.ms == 85'
invalid audio-delay-over-2000 2 invalid_value
invalid audio-delay-missing-ms 2 missing_field
echo ok
