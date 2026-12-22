#!/usr/bin/env bash
# Gate 07: fs_write with content, if_match, atomic replacement and creation, through the API and
# `salsa fs write`.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap 'fs_cleanup; jobs_cleanup' EXIT
fs_env
open_session

KEYS='["created","path","replacements","sha256","size"]'
shastr() { printf '%s' "$1" | sha256sum | cut -d' ' -f1; }

# body FILE PATH IF_MATCH CONTENT_FILE [base64]: writes an fs_write body with the file's content.
body() {
  if [[ ${5:-} == base64 ]]; then
    base64 -w0 "$4" >"$W/b64"
    jq -n --arg p "$2" --arg m "$3" --rawfile c "$W/b64" '{path: $p, if_match: $m, content: $c, encoding: "base64"}' >"$1"
  else
    jq -n --arg p "$2" --arg m "$3" --rawfile c "$4" '{path: $p, if_match: $m, content: $c}' >"$1"
  fi
}

# Create: mode 0644, created, no replacements.
F=$FS/w.txt
fs_write "{\"path\":\"$F\",\"if_match\":\"absent\",\"content\":\"one\\n\"}"
expect 200
jq -e --argjson keys "$KEYS" --arg p "$F" --arg sha "$(shastr $'one\n')" 'keys == $keys and .path == $p and
  .size == 4 and .sha256 == $sha and .created == true and .replacements == null' "$RESP" >/dev/null ||
  fail "creating $F: $(cat "$RESP")"
[[ $(cat "$F") == one ]] || fail "the new file holds $(cat "$F")"
[[ $(stat -c %a "$F") == 644 ]] || fail "a new file has mode $(stat -c %a "$F"), not 644"

# Creating over something that exists, a dangling symlink included, is refused.
fs_write "{\"path\":\"$F\",\"if_match\":\"absent\",\"content\":\"other\\n\"}"
expect 409 precondition_failed false
[[ $(cat "$F") == one ]] || fail "a refused create changed the file"
ln -s nowhere "$FS/dangling"
fs_write "{\"path\":\"$FS/dangling\",\"if_match\":\"absent\",\"content\":\"x\"}"
expect 409 precondition_failed false
[[ -L $FS/dangling && ! -e $FS/dangling ]] || fail "a refused create replaced a dangling symlink"
fs_write "{\"path\":\"$FS/no-such-dir/x\",\"if_match\":\"absent\",\"content\":\"x\"}"
expect 404 not_found false

# Replace with the right if_match; a stale one is refused, names the current sha256, changes nothing.
fs_write "{\"path\":\"$F\",\"if_match\":\"$(shastr $'one\n')\",\"content\":\"two\\n\"}"
expect 200
jq -e --arg sha "$(shastr $'two\n')" '.created == false and .replacements == null and .size == 4 and
  .sha256 == $sha' "$RESP" >/dev/null || fail "replacing $F: $(cat "$RESP")"
[[ $(cat "$F") == two ]] || fail "the replaced file holds $(cat "$F")"
fs_write "{\"path\":\"$F\",\"if_match\":\"$(shastr $'one\n')\",\"content\":\"three\\n\"}"
expect 409 precondition_failed false
jq -e --arg sha "$(shastr $'two\n')" '.error.message | contains($sha)' "$RESP" >/dev/null ||
  fail "a stale if_match's message doesn't give the current sha256: $(cat "$RESP")"
[[ $(cat "$F") == two ]] || fail "a stale write changed the file"

# The permission bits are kept; a symlink stays a symlink, and its target gets the content.
chmod 754 "$F"
fs_write "{\"path\":\"$F\",\"if_match\":\"$(shastr $'two\n')\",\"content\":\"three\\n\"}"
expect 200
[[ $(stat -c %a "$F") == 754 ]] || fail "a replaced file has mode $(stat -c %a "$F"), not 754"
ln -s w.txt "$FS/wlink"
fs_write "{\"path\":\"$FS/wlink\",\"if_match\":\"$(shastr $'three\n')\",\"content\":\"four\\n\"}"
expect 200
[[ -L $FS/wlink && $(readlink "$FS/wlink") == w.txt ]] || fail "a write through a symlink replaced the link"
[[ $(cat "$F") == four ]] || fail "a write through a symlink left $(cat "$F") in its target"

# Binary content through base64: every byte value, and 3 MiB of random bytes.
for i in $(seq 0 255); do printf "\\$(printf %03o "$i")"; done >"$W/bytes.bin"
body "$W/body1" "$FS/bytes.out" absent "$W/bytes.bin" base64
fs_write "@$W/body1"
expect 200
cmp -s "$FS/bytes.out" "$W/bytes.bin" || fail "the 256 byte values were written differently"
jq -e --arg sha "$(sha "$W/bytes.bin")" '.size == 256 and .sha256 == $sha' "$RESP" >/dev/null || fail "$(cat "$RESP")"
head -c 3145728 /dev/urandom >"$W/m3.bin"
body "$W/body2" "$FS/m3.out" absent "$W/m3.bin" base64
fs_write "@$W/body2"
expect 200
cmp -s "$FS/m3.out" "$W/m3.bin" || fail "3 MiB through base64 were written differently"
head -c 3145729 /dev/urandom >"$W/m3plus.bin"
body "$W/body3" "$FS/m3plus.out" absent "$W/m3plus.bin" base64
fs_write "@$W/body3"
expect 400 invalid_request false
head -c 5300000 /dev/zero | tr '\0' a >"$W/a5.txt"
body "$W/body4" "$FS/a5.out" absent "$W/a5.txt"
fs_write "@$W/body4"
expect 413 invalid_request false
[[ ! -e $FS/m3plus.out && ! -e $FS/a5.out ]] || fail "a refused write created its file"

# A directory that can't be written: permission_denied, even for a writable file; nothing changes.
mkdir "$FS/ro"
printf x >"$FS/ro/f"
chmod 666 "$FS/ro/f"
chmod 555 "$FS/ro"
fs_write "{\"path\":\"$FS/ro/f\",\"if_match\":\"$(shastr x)\",\"content\":\"y\"}"
expect 403 permission_denied false
[[ $(cat "$FS/ro/f") == x ]] || fail "a refused write changed $FS/ro/f"
chmod 755 "$FS/ro"

# Not a regular file, or over 16 MiB: precondition_failed. An edit of a missing file: not_found.
fs_write "{\"path\":\"$FS/ro\",\"if_match\":\"$(shastr x)\",\"content\":\"y\"}"
expect 409 precondition_failed false
fs_write "{\"path\":\"$FS/ro\",\"if_match\":\"absent\",\"content\":\"y\"}"
expect 409 precondition_failed false
head -c 16777217 /dev/zero >"$FS/s16plus.bin"
fs_write "{\"path\":\"$FS/s16plus.bin\",\"if_match\":\"$(sha "$FS/s16plus.bin")\",\"content\":\"y\"}"
expect 409 precondition_failed false
fs_write "{\"path\":\"$FS/missing\",\"if_match\":\"$(shastr x)\",\"edit\":{\"old_string\":\"x\",\"new_string\":\"y\"}}"
expect 404 not_found false

# Readers on the target see only whole versions: 20 replacements of a 1 MiB file, alternating two
# contents, while a loop hashes the file as fast as it can.
head -c 1048576 /dev/urandom >"$W/va.bin"
head -c 1048576 /dev/urandom >"$W/vb.bin"
V=$FS/versions.bin
cp "$W/va.bin" "$V"
(while :; do sha256sum <"$V" | cut -d' ' -f1; done >"$W/hashes" 2>/dev/null) &
reader=$!
cur=$(sha "$W/va.bin")
for i in $(seq 20); do
  if ((i % 2)); then next=$W/vb.bin; else next=$W/va.bin; fi
  cli_in "v$i" "$next" fs write --if-match "$cur" "dev-ssh:$V"
  want_rc "v$i" 0
  cur=$(sha "$next")
done
kill "$reader" 2>/dev/null || true
wait "$reader" 2>/dev/null || true
seen=$(sort -u "$W/hashes" | grep -cvxF -e "$(sha "$W/va.bin")" -e "$(sha "$W/vb.bin")" || true)
((seen == 0)) || fail "readers saw $seen hashes that are neither version: a write wasn't atomic"
(($(wc -l <"$W/hashes") >= 20)) || fail "the reader hashed the file only $(wc -l <"$W/hashes") times"

# The CLI: text and binary stdin, created and wrote lines, and a stale sha256.
printf 'hello\n' >"$W/t.txt"
cli_in c1 "$W/t.txt" fs write --if-match absent "dev-ssh:$FS/c1.txt"
want_rc c1 0
[[ $(cat "$W/c1.err") == "salsa: created dev-ssh:$FS/c1.txt: 6 bytes, sha256 $(sha "$W/t.txt")" ]] ||
  fail "salsa fs write's stderr: $(cat "$W/c1.err")"
cli_in c2 "$W/bytes.bin" fs write --if-match "$(sha "$W/t.txt")" "dev-ssh:$FS/c1.txt"
want_rc c2 0
cmp -s "$FS/c1.txt" "$W/bytes.bin" || fail "binary stdin was written differently"
[[ $(cat "$W/c2.err") == "salsa: wrote dev-ssh:$FS/c1.txt: 256 bytes, sha256 $(sha "$W/bytes.bin")" ]] ||
  fail "salsa fs write's stderr: $(cat "$W/c2.err")"
cli_in c3 "$W/t.txt" fs write --if-match "$(sha "$W/t.txt")" "dev-ssh:$FS/c1.txt"
want_rc c3 125
grep -q '^salsa: precondition_failed: ' "$W/c3.err" || fail "a stale write printed $(cat "$W/c3.err")"
cli c4 fs write "dev-ssh:$FS/c4.txt"
want_rc c4 125

# Content never reaches the server's log; no temporary file is left anywhere.
marker="content-marker-$RANDOM$RANDOM"
fs_write "{\"path\":\"$FS/marker.txt\",\"if_match\":\"absent\",\"content\":\"$marker\"}"
expect 200
if grep -qF "$marker" "$SALSA_STATE/stderr" "$SALSA_STATE/stdout"; then fail "the server's log holds file content"; fi
no_temps "$FS"
echo ok
