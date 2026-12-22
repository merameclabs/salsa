#!/usr/bin/env bash
# Gate 34: the golden vectors hold these named cases: channel 2's Received, Visibility and Lost;
# Resume's and Resumed's display_seq; Closed's display_lost; and their invalid forms. Rust
# (swp_golden_vectors) and TypeScript (vectors.test.ts) both run them.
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

valid received 2 Received
holds received '.frame == 42' "isn't Received with frame 42"
valid visibility-visible 2 Visibility
valid visibility-hidden 2 Visibility
valid visibility-away 2 Visibility
holds visibility-visible '.state == "visible"' "doesn't carry state visible"
holds visibility-hidden '.state == "hidden"' "doesn't carry state hidden"
holds visibility-away '.state == "away"' "doesn't carry state away"
valid lost 2 Lost
valid resume-display-seq 0 Resume
holds resume-display-seq '.egress == "passthrough" and .display_seq == 1234' "isn't a passthrough Resume with display_seq 1234"
valid resumed-display-seq 0 Resumed
holds resumed-display-seq '.display_seq == 1234' "isn't a Resumed with display_seq 1234"
valid closed-display-lost 0 Closed
holds closed-display-lost '.reason == "display_lost"' "isn't Closed with reason display_lost"

invalid received-zero-frame 2 invalid_value
invalid received-missing-frame 2 missing_field
invalid visibility-unknown-state 2 invalid_value
invalid visibility-missing-state 2 missing_field
invalid resume-display-seq-zero 0 invalid_value
# Gate 33's: type 63 is still unknown on channel 2.
invalid feedback-unknown-type 2 unknown_message_type
echo "ok: the feedback's and the resume's named vectors"
