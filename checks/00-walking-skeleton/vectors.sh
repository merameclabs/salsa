#!/usr/bin/env bash
# Gate 00: the SWP golden vectors have the required shape and coverage, and both the Rust and
# the TypeScript implementations read them. Later gates check their own messages with
# vectors-cover.sh.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
f=testdata/swp/vectors.json
[[ -f $f ]] || fail "$f is missing"
jq -e '.cases | type == "array"' "$f" >/dev/null || fail "$f must look like {\"cases\": [...]}"

jq -e '[.cases[] | (.name | type == "string")
        and (.hex | type == "string" and test("^([0-9a-f]{2})*$"))
        and ((.canonical_hex == null) or (.canonical_hex | type == "string" and test("^([0-9a-f]{2})*$")))
        and (if .kind == "frame" then ((.error != null) != (.frames != null))
             elif .kind == "message" then ((.channel | type == "number") and ((.error != null) != (.message != null)))
             else false end)] | all' "$f" >/dev/null ||
  fail "each case needs a name, lowercase hex, and either kind frame (frames or error) or kind message (channel, and message or error)"
jq -e '[.cases[].name] | length == (unique | length)' "$f" >/dev/null || fail "case names must be unique"

total=$(jq '.cases | length' "$f")
invalid=$(jq '[.cases[] | select(.error != null)] | length' "$f")
control=$(jq '[.cases[] | select(.kind == "message" and .channel == 0)] | length' "$f")
((total >= 25)) || fail "need at least 25 cases; have $total"
((invalid >= 8)) || fail "need at least 8 invalid cases (with \"error\"); have $invalid"
((control >= 5)) || fail "need at least 5 message cases on channel 0; have $control"

codes='["truncated","reserved_flags","frame_too_large","message_too_large","unknown_message_type","missing_field","duplicate_field","invalid_utf8","invalid_value"]'
jq -e --argjson codes "$codes" '[.cases[] | select(.error != null) | .error as $e | $codes | index($e) != null] | all' \
  "$f" >/dev/null || fail "an invalid case uses an error code that isn't in the spec's list"
jq -e '[.cases[] | select(.canonical_hex != null)] | length > 0' "$f" >/dev/null ||
  fail "no case has canonical_hex, so the unknown-tag (or non-minimal varint) rule is untested"
jq -e '[.cases[] | .frames[]? | select((.flags // 0) % 2 == 1)] | length > 0' "$f" >/dev/null ||
  fail "no vector sets the MORE flag"
for min in 64 16384 1073741824; do # channel ids that need 2-, 4- and 8-byte varints
  jq -e --argjson m "$min" '[.cases[] | .frames[]? | select(.channel >= $m)] | length > 0' "$f" >/dev/null ||
    fail "no frame vector has a channel id >= $min, so a varint length is untested"
done
bash "$(dirname "$0")/vectors-cover.sh" 0:Hello 0:Welcome 0:Ping 0:Pong 0:Error >/dev/null

grep -rqs 'testdata/swp/vectors.json' crates/salsa-proto || fail "no Rust code in crates/salsa-proto reads $f"
# The browser's SWP code is in web/packages/client.
grep -rqs --exclude-dir=node_modules --exclude-dir=dist 'testdata/swp/vectors.json' web/src web/packages ||
  fail "no TypeScript in web/src or web/packages reads $f"
echo "ok: $total cases ($invalid invalid, $control on channel 0)"
