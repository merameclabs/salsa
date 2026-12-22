#!/usr/bin/env bash
# Gate 37: the named golden vectors: Open.keyboard's eight layout ids and an unknown one (channel
# 0), and channel 1's Sync. Rust and TypeScript both run every vector; this stops one from being
# dropped, and pins the id list in both languages.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
f=testdata/swp/vectors.json
for id in us gb de fr es it se jp; do
  jq -e --arg n "open-keyboard-$id" --arg id "$id" '[.cases[] | select(.name == $n)] | length == 1
    and (.[0] | .kind == "message" and .channel == 0 and .message.type == "Open"
      and .message.target == "dev-rdp" and .message.keyboard == $id and (has("error") | not))' \
    "$f" >/dev/null || fail "$f has no valid channel-0 Open case open-keyboard-$id with keyboard $id"
done
invalid() { # NAME CHANNEL ERROR
  jq -e --arg n "$1" --argjson ch "$2" --arg e "$3" '[.cases[] | select(.name == $n)] | length == 1
    and (.[0] | .kind == "message" and .channel == $ch and .error == $e)' "$f" >/dev/null ||
    fail "$f has no channel-$2 case named $1 with error $3"
}
sync() { # NAME LOCKS
  jq -e --arg n "$1" --argjson l "$2" '[.cases[] | select(.name == $n)] | length == 1
    and (.[0] | .kind == "message" and .channel == 1 and .message.type == "Sync"
      and .message.locks == $l and (has("error") | not))' "$f" >/dev/null ||
    fail "$f has no valid channel-1 Sync case named $1 with locks $2"
}
invalid open-keyboard-unknown 0 invalid_value
sync sync-caps-num 6
sync sync-none 0
invalid sync-over-15 1 invalid_value
invalid sync-missing-locks 1 missing_field
echo ok
