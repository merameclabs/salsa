#!/usr/bin/env bash
# Gate 07: fs_write's Claude-Code-style edits, through the API and `salsa fs edit`.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap 'fs_cleanup; jobs_cleanup' EXIT
fs_env
open_session

E=$FS/e.txt

# start CONTENT: writes CONTENT (printf %b escapes) to $E.
start() { printf '%b' "$1" >"$E"; }

# edit OLD NEW [REPLACE_ALL] [IF_MATCH]: an fs_write edit of $E (if_match: its current sha256).
edit() {
  local m=${4:-$(sha "$E")}
  jq -n --arg p "$E" --arg m "$m" --arg o "$1" --arg n "$2" --argjson r "${3:-false}" \
    '{path: $p, if_match: $m, edit: {old_string: $o, new_string: $n, replace_all: $r}}' >"$W/edit.json"
  fs_write "@$W/edit.json"
}

# now CONTENT: $E holds exactly CONTENT (printf %b escapes), and the last result describes it.
now() {
  printf '%b' "$1" >"$W/want"
  cmp -s "$E" "$W/want" || fail "after the edit the file holds $(od -c "$E" | head -5), want $(od -c "$W/want" | head -5)"
}
result() { # REPLACEMENTS
  jq -e --argjson n "$1" --arg sha "$(sha "$E")" --argjson size "$(wc -c <"$E")" \
    '.replacements == $n and .sha256 == $sha and .size == $size and .created == false' "$RESP" >/dev/null ||
    fail "the edit's result: $(cat "$RESP")"
}
unchanged() { # what the file held before a refused edit
  cmp -s "$E" "$W/before" || fail "a refused edit changed the file"
}

# A unique match.
start 'port = 8080\nhost = a\n'
edit 'port = 8080' 'port = 9090'
expect 200
now 'port = 9090\nhost = a\n'
result 1

# Not found, and several matches without replace_all (the message has the count); then replace_all.
cp "$E" "$W/before"
edit 'port = 7070' 'port = 1'
expect 409 precondition_failed false
grep -qi 'not found' "$RESP" || fail "an edit that matches nothing said $(cat "$RESP")"
unchanged
start 'x = 1\nx = 1\nx = 1\n'
cp "$E" "$W/before"
edit 'x = 1' 'x = 2'
expect 409 precondition_failed false
jq -e '.error.message | test("\\b3\\b")' "$RESP" >/dev/null || fail "an edit that matches 3 times said $(cat "$RESP")"
unchanged
edit 'x = 1' 'x = 2' true
expect 200
now 'x = 2\nx = 2\nx = 2\n'
result 3

# Occurrences are counted without overlap, left to right.
start 'aaa'
edit 'aa' 'b'
expect 200
now 'ba'
result 1
start 'aaaa'
edit 'aa' 'b'
expect 409 precondition_failed false
jq -e '.error.message | test("\\b2\\b")' "$RESP" >/dev/null || fail "aa in aaaa: $(cat "$RESP")"
edit 'aa' 'b' true
expect 200
now 'bb'
result 2

# new_string is literal; deletion; several lines; CRLF only as written; bytes that aren't UTF-8.
start 'v=1\n'
edit '1' '$&-$1-\1-$$'
expect 200
now 'v=$&-$1-\\1-$$\n'
start 'a\nb\nc\n'
edit $'b\n' ''
expect 200
now 'a\nc\n'
start 'fn a() {\n  1\n}\n'
edit $'{\n  1\n}' $'{\n  2\n}'
expect 200
now 'fn a() {\n  2\n}\n'
start 'a\r\nb\r\n'
cp "$E" "$W/before"
edit $'a\n' 'x'
expect 409 precondition_failed false
unchanged
edit $'a\r\n' $'x\r\n'
expect 200
now 'x\r\nb\r\n'
start '\0377\0376key=1\0377'
edit 'key=1' 'key=2'
expect 200
now '\0377\0376key=2\0377'

# Refused by the edge: an empty old_string, old equal to new, and absent with an edit.
start 'same\n'
cp "$E" "$W/before"
edit '' 'x'
expect 400 invalid_request false
edit 'same' 'same'
expect 400 invalid_request false
edit 'same' 'other' false absent
expect 400 invalid_request false
unchanged

# A stale if_match.
edit 'same' 'other' false "$(printf 'stale' | sha256sum | cut -d' ' -f1)"
expect 409 precondition_failed false
unchanged

# The CLI.
start 'port = 9090\nport = 9090\nname = x\n'
cli e1 fs edit --if-match "$(sha "$E")" --old 'name = x' --new 'name = y' "dev-ssh:$E"
want_rc e1 0
now 'port = 9090\nport = 9090\nname = y\n'
[[ $(cat "$W/e1.err") == "salsa: edited dev-ssh:$E: 1 replaced; $(wc -c <"$E") bytes, sha256 $(sha "$E")" ]] ||
  fail "salsa fs edit's stderr: $(cat "$W/e1.err")"
cli e2 fs edit --if-match "$(sha "$E")" --old 'port = 9090' --new 'port = 1' "dev-ssh:$E"
want_rc e2 125
grep -q '^salsa: precondition_failed: ' "$W/e2.err" || fail "two matches without --replace-all printed $(cat "$W/e2.err")"
cli e3 fs edit --if-match "$(sha "$E")" --old 'port = 9090' --new 'port = 1' --replace-all "dev-ssh:$E"
want_rc e3 0
now 'port = 1\nport = 1\nname = y\n'
[[ $(cat "$W/e3.err") == "salsa: edited dev-ssh:$E: 2 replaced; $(wc -c <"$E") bytes, sha256 $(sha "$E")" ]] ||
  fail "salsa fs edit --replace-all's stderr: $(cat "$W/e3.err")"
cli e4 fs edit --if-match "$(printf 'stale' | sha256sum | cut -d' ' -f1)" --old 'name = y' --new 'name = z' "dev-ssh:$E"
want_rc e4 125
grep -q '^salsa: precondition_failed: ' "$W/e4.err" || fail "a stale sha256 printed $(cat "$W/e4.err")"
no_temps "$FS"
echo ok
