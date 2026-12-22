#!/usr/bin/env bash
# Gate 33: the golden vectors hold these named cases: `egress: passthrough` on Open, Join and
# Resume; channel 2's Presented, valid and invalid; and gate 25's open-egress-unknown, still
# invalid_value but no longer carrying `passthrough`, which is valid. Rust (swp_golden_vectors) and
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

valid open-egress-passthrough 0 Open
valid join-egress-passthrough 0 Join
valid resume-egress-passthrough 0 Resume
valid presented 2 Presented
holds open-egress-passthrough '.egress == "passthrough"' "doesn't carry egress passthrough"
holds join-egress-passthrough '.egress == "passthrough"' "doesn't carry egress passthrough"
holds resume-egress-passthrough '.egress == "passthrough"' "doesn't carry egress passthrough"
holds presented '.frame == 42' "isn't Presented with frame 42"

invalid presented-zero-frame 2 invalid_value
invalid presented-missing-frame 2 missing_field
invalid feedback-unknown-type 2 unknown_message_type
invalid open-egress-unknown 0 invalid_value
# Its egress string, in its hex: `unknown-egress`, and never `passthrough`, which is valid now.
hex=$(jq -er '.cases[] | select(.name == "open-egress-unknown") | .hex' "$f")
want=$(printf '%s' 'unknown-egress' | od -An -tx1 | tr -d ' \n')
passthrough=$(printf '%s' 'passthrough' | od -An -tx1 | tr -d ' \n')
[[ $hex == *"$want"* ]] || fail "open-egress-unknown doesn't carry egress unknown-egress: $hex"
[[ $hex != *"$passthrough"* ]] || fail "open-egress-unknown still carries passthrough: $hex"
echo "ok: passthrough's and feedback's named vectors"
