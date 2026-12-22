#!/usr/bin/env bash
# Gate 45: the golden vectors hold the named cases: valid Stills and Watchers, egress stills on
# Join and Resume, and the invalid cases of both messages' rules, each with its error code.
# `video-unknown-type` stays unknown (type 63: type 3 is Still). Rust (swp_golden_vectors) and
# TypeScript (vectors.test.ts) both run them.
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

valid still-join 17 Still
valid still-budget 17 Still
valid watchers-two 0 Watchers
valid join-egress-stills 0 Join
valid resume-egress-stills 0 Resume
holds still-join '.reason == "join" and .width <= .surface_width and .height <= .surface_height' \
  "isn't a join Still within its surface"
holds still-budget '.reason == "budget"' "isn't a Still with reason budget"
jq -e '[.cases[] | select(.name == "still-join" or .name == "still-budget") | .hex | test("ffd8")] | length == 2 and all' \
  "$f" >/dev/null || fail "the valid Stills' data doesn't hold a JPEG's FF D8"
holds watchers-two '.count == 2 and .numbers == [1, 2] and .roles == ["controller", "viewer"] and .you == 2' \
  "isn't Watchers of count 2, numbers [1, 2], controller and viewer, you 2"
holds join-egress-stills '.egress == "stills"' "doesn't carry egress stills"
holds resume-egress-stills '.egress == "stills"' "doesn't carry egress stills"

for c in still-zero-width:invalid_value still-wider-than-surface:invalid_value still-unknown-reason:invalid_value \
  still-empty-data:invalid_value still-missing-data:missing_field; do
  invalid "${c%%:*}" 17 "${c#*:}"
done
for c in watchers-no-numbers watchers-unequal-lists watchers-unknown-role watchers-you-not-listed \
  watchers-count-below-listed watchers-numbers-not-increasing; do
  invalid "$c" 0 invalid_value
done
invalid video-unknown-type 17 unknown_message_type
jq -e '[.cases[] | select(.name == "video-unknown-type") | .hex] == ["3f010101"]' "$f" >/dev/null ||
  fail "video-unknown-type isn't type 63 (3f010101): type 3 is Still"
echo "ok: the Still, Watchers and egress stills vectors"
