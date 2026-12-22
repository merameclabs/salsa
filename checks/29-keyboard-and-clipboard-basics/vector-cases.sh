#!/usr/bin/env bash
# Gate 29: the clipboard channel's named golden vectors, each on channel 6 with its outcome. Rust
# and TypeScript both run every vector; this stops one from being dropped.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
f=testdata/swp/vectors.json
valid() { # NAME
  jq -e --arg n "$1" '[.cases[] | select(.name == $n)] | length == 1 and (.[0]
    | .kind == "message" and .channel == 6 and .message.type == "Text"
      and (.message.text | type == "string" and length >= 1) and (has("error") | not))' "$f" >/dev/null ||
    fail "$f has no valid channel-6 Text case named $1"
}
invalid() { # NAME ERROR
  jq -e --arg n "$1" --arg e "$2" '[.cases[] | select(.name == $n)] | length == 1 and (.[0]
    | .kind == "message" and .channel == 6 and .error == $e)' "$f" >/dev/null ||
    fail "$f has no channel-6 case named $1 with error $2"
}
valid clipboard_text
valid clipboard_text_unicode
# The second one holds a character outside the BMP: four bytes of UTF-8.
jq -e '.cases[] | select(.name == "clipboard_text_unicode") | .message.text
  | explode | any(. > 65535)' "$f" >/dev/null || fail "clipboard_text_unicode has no character beyond U+FFFF"
invalid clipboard_text_empty invalid_value
invalid clipboard_text_missing missing_field
invalid clipboard_text_invalid_utf8 invalid_utf8
invalid clipboard_unknown_type unknown_message_type
echo ok
