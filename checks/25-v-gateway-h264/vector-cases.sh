#!/usr/bin/env bash
# Gate 25: the golden vectors hold the named cases: a valid case for each video message and for
# `egress` on Open, Join and Resume, Closed's display_failed, and the invalid cases for the video
# channel's rules, each with its error code. Rust (swp_golden_vectors) and TypeScript
# (vectors.test.ts) both run them.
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

valid video-config 17 VideoConfig
valid video-frame-key 17 VideoFrame
valid video-frame-refine 17 VideoFrame
valid open-egress-rects 0 Open
valid join-egress-v 0 Join
valid resume-egress-rects 0 Resume
valid closed-display-failed 0 Closed
holds video-config '(.codec | test("^avc1\\.[0-9a-f]{6}$")) and .picture_width <= .width and .picture_height <= .height' \
  "isn't a VideoConfig with an avc1 codec and a picture within its size"
holds video-frame-key '.key == true and .refine == false and (.data | length > 0)' "isn't a key frame with data"
holds video-frame-refine '.key == false and .refine == true' "isn't a refinement delta frame"
holds open-egress-rects '.egress == "rects"' "doesn't carry egress rects"
holds join-egress-v '.egress == "v"' "doesn't carry egress v"
holds resume-egress-rects '.egress == "rects"' "doesn't carry egress rects"
holds closed-display-failed '.reason == "display_failed"' "isn't Closed with reason display_failed"

for c in video-config-bad-codec:invalid_value video-config-zero-width:invalid_value \
  video-config-picture-wider:invalid_value video-config-missing-codec:missing_field video-frame-zero:invalid_value \
  video-frame-empty-data:invalid_value video-frame-missing-key:missing_field video-unknown-type:unknown_message_type; do
  invalid "${c%%:*}" 17 "${c#*:}"
done
invalid open-egress-unknown 0 invalid_value
echo "ok: the video channel's and egress's named vectors"
