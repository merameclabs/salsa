#!/usr/bin/env bash
# Gate 04: the golden vectors cover the terminal client's fields: a valid Key and Paste
# with seq, a valid Diff with colors and echo_ack, the five invalid cases, and
# diff-incremental-unknown-tag still decoding with neither new field.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
f=testdata/swp/vectors.json
[[ -f $f ]] || fail "$f is missing"
valid() { # TYPE JQ_CONDITION DESCRIPTION
  jq -e --arg ty "$1" "[.cases[] | select(.kind == \"message\" and .channel == 3 and .error == null
    and .message.type? == \$ty) | select($2)] | length > 0" "$f" >/dev/null || fail "no valid $3"
}
valid Key '(.message.seq | type) == "number" and .message.seq >= 1' "Key vector with seq"
valid Paste '(.message.seq | type) == "number" and .message.seq >= 1' "Paste vector with seq"
valid Diff '(.message.colors | length) == 3 and (.message.echo_ack | type) == "number"' \
  "Diff vector with a 3-value colors and an echo_ack"
for name in key-seq-zero paste-seq-zero diff-colors-two-values diff-colors-out-of-range \
  diff-echo-ack-zero; do
  jq -e --arg n "$name" '[.cases[] | select(.name == $n and .channel == 3
    and .error == "invalid_value")] | length == 1' "$f" >/dev/null ||
    fail "no invalid_value vector named $name on channel 3"
done
jq -e '[.cases[] | select(.name == "diff-incremental-unknown-tag" and .error == null
  and .message.type == "Diff" and .message.colors == null and .message.echo_ack == null
  and .canonical_hex != null)] | length == 1' "$f" >/dev/null ||
  fail "diff-incremental-unknown-tag must still decode to a Diff with an unknown tag, without colors or echo_ack"
echo "ok: Key and Paste carry seq, Diff carries colors and echo_ack, and the invalid cases exist"
