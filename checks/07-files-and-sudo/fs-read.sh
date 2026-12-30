#!/usr/bin/env bash
# Gate 07: fs_read through the API and `salsa fs read`.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap 'fs_cleanup; jobs_cleanup' EXIT
fs_env
open_session

KEYS='["content","encoding","next_offset","offset","path","sha256","size","truncated"]'

# read_ok BODY FILTER [JQ ARGS…]: fs_read BODY is 200, with exactly the result's keys, `truncated` is
# right, and FILTER holds.
read_ok() {
  local body=$1 filter=$2
  shift 2
  fs_read "$body"
  expect 200
  jq -e --argjson keys "$KEYS" "$@" "(keys == \$keys) and (.truncated == (.next_offset < .size)) and ($filter)" "$RESP" >/dev/null ||
    fail "fs_read $body: $(head -c 400 "$RESP")"
}

# The table of cases, on `hello\nwörld\n` (13 bytes; ö is c3 b6 at offsets 7 and 8).
A=$FS/a.txt
printf 'hello\nwörld\n' >"$A"
read_ok "{\"path\":\"$A\"}" '.path == $p and .size == 13 and .sha256 == $sha and .offset == 0 and
  .next_offset == 13 and .encoding == "utf-8" and .content == "hello\nwörld\n"' --arg p "$A" --arg sha "$(sha "$A")"
read_ok "{\"path\":\"$A\",\"offset\":6,\"limit\":2}" '.next_offset == 7 and .encoding == "utf-8" and .content == "w"'
read_ok "{\"path\":\"$A\",\"offset\":6,\"limit\":3}" '.next_offset == 9 and .encoding == "utf-8" and .content == "wö"'
read_ok "{\"path\":\"$A\",\"offset\":7,\"limit\":1}" '.next_offset == 8 and .encoding == "base64" and .content == "ww=="'
read_ok "{\"path\":\"$A\",\"offset\":8,\"limit\":2}" '.next_offset == 10 and .encoding == "base64" and .content == "tnI="'
read_ok "{\"path\":\"$A\",\"offset\":13}" '.offset == 13 and .next_offset == 13 and .encoding == "utf-8" and .content == ""'
read_ok "{\"path\":\"$A\",\"limit\":0}" '.next_offset == 0 and .content == "" and .size == 13 and .sha256 == $sha' \
  --arg sha "$(sha "$A")"
fs_read "{\"path\":\"$A\",\"offset\":14}"
expect 400 out_of_bounds false

# Binary: every byte value, and a character cut off at the end of the file.
for i in $(seq 0 255); do printf "\\$(printf %03o "$i")"; done >"$FS/bytes.bin"
[[ $(wc -c <"$FS/bytes.bin") == 256 ]] || fail "the byte file has $(wc -c <"$FS/bytes.bin") bytes"
read_ok "{\"path\":\"$FS/bytes.bin\"}" '.size == 256 and .next_offset == 256 and .encoding == "base64" and
  .content == $b and .sha256 == $sha' --arg b "$(base64 -w0 "$FS/bytes.bin")" --arg sha "$(sha "$FS/bytes.bin")"
printf 'ab\303' >"$FS/trunc.txt"
read_ok "{\"path\":\"$FS/trunc.txt\"}" '.next_offset == 3 and .encoding == "base64" and .content == "YWLD"'

# 16 MiB has a sha256; one byte more is large: no sha256, the size from STAT, and windows anywhere.
head -c 16777216 /dev/urandom >"$FS/s16.bin"
read_ok "{\"path\":\"$FS/s16.bin\",\"limit\":0}" '.size == 16777216 and .sha256 == $sha' --arg sha "$(sha "$FS/s16.bin")"
cp "$FS/s16.bin" "$FS/s16plus.bin"
printf x >>"$FS/s16plus.bin"
read_ok "{\"path\":\"$FS/s16plus.bin\",\"limit\":0}" '.size == 16777217 and .sha256 == null'
# The 10-byte window at its end starts with 0xff, a byte UTF-8 never holds, so it is binary
# whatever the random bytes are (10 random bytes alone are valid UTF-8 about once in 350 runs).
{ head -c 19999990 /dev/urandom; printf '\377'; head -c 9 /dev/urandom; } >"$FS/big.bin"
read_ok "{\"path\":\"$FS/big.bin\",\"offset\":19999990,\"limit\":100}" '.size == 20000000 and .sha256 == null and
  .next_offset == 20000000 and .encoding == "base64" and .content == $b' --arg b "$(tail -c 10 "$FS/big.bin" | base64 -w0)"
read_ok "{\"path\":\"$FS/big.bin\",\"offset\":1000,\"limit\":1048576}" '.next_offset == 1049576'
fs_read "{\"path\":\"$FS/big.bin\",\"offset\":20000001}"
expect 400 out_of_bounds false

# Symlinks are followed; a dangling one is not_found.
ln -s a.txt "$FS/link"
read_ok "{\"path\":\"$FS/link\"}" '.content == "hello\nwörld\n" and .path == $p' --arg p "$FS/link"
ln -s missing "$FS/dangling"
fs_read "{\"path\":\"$FS/dangling\"}"
expect 404 not_found false

# Errors.
fs_read "{\"path\":\"$FS/missing\"}"
expect 404 not_found false
fs_read "{\"path\":\"$FS\"}"
expect 409 precondition_failed false
mkfifo "$FS/fifo"
t0=$(stamp)
fs_read "{\"path\":\"$FS/fifo\"}"
expect 409 precondition_failed false
(($(ms_since "$t0") < 5000)) || fail "reading a FIFO took $(ms_since "$t0") ms"
printf x >"$FS/locked"
chmod 000 "$FS/locked"
fs_read "{\"path\":\"$FS/locked\"}"
expect 403 permission_denied false
mkdir "$FS/lockdir"
printf x >"$FS/lockdir/f"
chmod 000 "$FS/lockdir"
fs_read "{\"path\":\"$FS/lockdir/f\"}"
expect 403 permission_denied false
chmod 755 "$FS/lockdir"
fs_read '{"path":"tmp/x"}'
expect 400 invalid_request false

# An fs request uses a short script's channel: it works while every job slot is held and a job is
# queued (max_sessions 10: nine job slots). The jobs end by their timeout.
H1=$H
open_session '{"target":"dev-ssh","open_key":"busy"}'
for _ in $(seq 10); do
  run_job '{"cmd":"sleep 30","login":false,"yield_ms":0,"timeout_ms":3000}'
done
[[ $ST == queued ]] || fail "the tenth job is $ST, not queued"
t0=$(stamp)
read_ok "{\"path\":\"$A\"}" '.size == 13'
(($(ms_since "$t0") < 2000)) || fail "fs_read waited $(ms_since "$t0") ms while the job slots were full"
H=$H1

# The CLI.
REF=dev-ssh:$A
cli r1 fs read "$REF"
want_rc r1 0
cmp -s "$W/r1.out" "$A" || fail "salsa fs read printed $(head -c 100 "$W/r1.out" | od -c | head -3)"
[[ $(cat "$W/r1.err") == "salsa: $REF: 13 bytes, sha256 $(sha "$A")" ]] || fail "salsa fs read's stderr: $(cat "$W/r1.err")"
cli r2 fs read --offset 6 --limit 3 "$REF"
want_rc r2 0
[[ $(cat "$W/r2.out") == "wö" ]] || fail "--offset 6 --limit 3 printed $(cat "$W/r2.out")"
[[ $(cat "$W/r2.err") == "salsa: $REF: 13 bytes, sha256 $(sha "$A"); read on with: salsa fs read --offset 9 $REF" ]] ||
  fail "a partial read's stderr: $(cat "$W/r2.err")"
cli r3 fs read --json "$REF"
want_rc r3 0
jq -e --argjson keys "$KEYS" 'keys == $keys and .content == "hello\nwörld\n"' "$W/r3.out" >/dev/null ||
  fail "salsa fs read --json printed $(cat "$W/r3.out")"
[[ ! -s $W/r3.err ]] || fail "salsa fs read --json wrote to stderr: $(cat "$W/r3.err")"

head -c 5242880 /dev/urandom >"$FS/m5.bin"
cli r4 fs read "dev-ssh:$FS/m5.bin"
want_rc r4 0
cmp -s "$W/r4.out" "$FS/m5.bin" || fail "a 5 MiB file read back differently"
[[ $(cat "$W/r4.err") == "salsa: dev-ssh:$FS/m5.bin: 5242880 bytes, sha256 $(sha "$FS/m5.bin")" ]] ||
  fail "the 5 MiB read's stderr: $(cat "$W/r4.err")"
cli r5 fs read "dev-ssh:$FS/big.bin"
want_rc r5 0
cmp -s "$W/r5.out" "$FS/big.bin" || fail "a 20 MB file read back differently"
[[ $(cat "$W/r5.err") == "salsa: dev-ssh:$FS/big.bin: 20000000 bytes, no sha256 (over 16 MiB)" ]] ||
  fail "the 20 MB read's stderr: $(cat "$W/r5.err")"
# 3 MiB of € (3 bytes each): 1 MiB windows cut characters, so the pages are trimmed.
python3 -I -c 'import sys; sys.stdout.buffer.write("€".encode() * 1048576)' >"$FS/euro.txt"
cli r6 fs read "dev-ssh:$FS/euro.txt"
want_rc r6 0
cmp -s "$W/r6.out" "$FS/euro.txt" || fail "a text file paged across cut characters read back differently"
cli r7 fs read "dev-ssh:$FS/missing"
want_rc r7 125
grep -q '^salsa: not_found: ' "$W/r7.err" || fail "a missing file printed $(cat "$W/r7.err")"
cli r8 fs read dev-ssh
want_rc r8 125
echo ok
