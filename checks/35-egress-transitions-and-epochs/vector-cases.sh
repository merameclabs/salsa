#!/usr/bin/env bash
# Gate 35: the golden vectors hold this named case, an Epoch with the reason `reset`; gate 24's
# Epoch cases are unchanged. Rust (swp_golden_vectors) and TypeScript (vectors.test.ts) both run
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

valid display-epoch-reset 16 Epoch
holds display-epoch-reset '.epoch == 2 and .reason == "reset"' "isn't Epoch 2 with reason reset"
# Gate 24's: unchanged.
valid epoch-start 16 Epoch
holds epoch-start '.epoch == 1 and .reason == "start"' "isn't Epoch 1 with reason start"
invalid epoch-unknown-reason 16 invalid_value
echo "ok: the Epoch's named vectors"
