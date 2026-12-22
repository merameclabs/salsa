#!/usr/bin/env bash
# Gate 16: input recording and its redaction, black-box, with `[recording] input = true` on salsa
# serve --dev (at RUST_LOG=debug) and the test sshd.
# - A typed command and a pasted one are `input` records, and so is Enter. The paste waits for the
#   typed command's output and the next prompt (`typed-''M1` on the command line, so its echo isn't
#   the output): a paste written while the shell hasn't yet read the Enter before it is echoed only
#   after that command's output, so the fence rightly redacts it.
# - A secret typed at a `read -rs` prompt is redacted: `redacted` records hold at least its length,
#   and no 4-character piece of it is in any input record.
# - The secret is nowhere: not in the decoded input or output, the cast, the server's log, or any
#   file of the state directory.
# - verify --json counts input and redacted bytes; the cast has i events and a redaction marker.
# - With the kitty keyboard protocol reporting key releases (`CSI > 3 u`), a second secret typed
#   at `read -rs` as presses and releases leaves no release of its keys (`CSI code;1:3u`, which
#   names the key) in an input record. (Added for VR-1.2.)
set -euo pipefail
source "$REPO_ROOT/checks/16-terminal-recording-and-playback/lib.sh"
trap cleanup16 EXIT

M1=$(head -c 6 /dev/urandom | od -An -tx1 | tr -d ' \n')
M2=$(head -c 6 /dev/urandom | od -An -tx1 | tr -d ' \n')
# Q, then 11 capital letters: nothing the shell prints after it holds them in order.
# (64 random bytes hold 11 capitals only about 4% of the time, so the letters are drawn one by one.)
SECRET=Q$(python3 -I -c 'import secrets, string; print("".join(secrets.choice(string.ascii_uppercase) for _ in range(11)))')
((${#SECRET} == 12)) || fail "couldn't make a 12-letter secret"
seen_value "$SECRET"
# Lower-case letters, which a key's release code names exactly.
KSECRET=$(python3 -I -c 'import secrets, string; print("".join(secrets.choice(string.ascii_lowercase) for _ in range(12)))')
((${#KSECRET} == 12)) || fail "couldn't make a 12-letter secret"
seen_value "$KSECRET"
kitty_keys() { # TEXT: a press and a release for each letter
  local a c i
  for ((i = 0; i < ${#1}; i++)); do
    c=${1:i:1}
    for a in press release; do
      jq -nc --arg k "$c" --arg code "Key${c^^}" --arg a "$a" '{key: {key: $k, code: $code, mods: 0, action: $a}}'
    done
  done
}

mapfile -t KSTEPS < <(kitty_keys "$KSECRET")

export RUST_LOG=debug
rec_serve inp "$(printf '[recording]\ninput = true')"
term_run s '{"wait_prompt": true}' "$(ty "echo typed-''$M1")" "$(waitfor "typed-$M1")" '{"wait_prompt": true}' \
  "$(jq -nc --arg p "printf 'PASTED-%s\n' $M2" '{paste: $p}')" "$(ty "")" "$(waitfor "PASTED-$M2")" \
  "$(ty "read -rs -p \"\$(printf 'SEC%s: ' RET)\" s; echo; echo \"len=\${#s}\"")" "$(waitfor "SECRET:")" \
  "$(ty "$SECRET")" "$(waitfor "len=12")" \
  "$(ty "printf '\\e[>3u'; read -rs -p \"\$(printf 'KIT%s: ' TY)\" k; printf '\\e[<u'; echo; printf 'K%s\\n' DONE")" "$(waitfor "KITTY:")" \
  "${KSTEPS[@]}" "$(ty "")" "$(waitfor "KDONE")" \
  "$(ty exit)" '{"wait_closed": true}'
SID=$(sid_of s)
complete() {
  rcli v verify "$SID" --json
  [[ $RC == 0 ]] && jq -e '.state == "complete"' "$W/v.out" >/dev/null
}
until_ok 10 complete || fail "the recording of $SID wasn't complete within 10 s of the exit: $(cat "$W/v.out" "$W/v.err")"
jq -e '.input_bytes > 0 and .redacted_bytes >= 12' "$W/v.out" >/dev/null ||
  fail "verify counts $(jq -c '{input_bytes, redacted_bytes}' "$W/v.out"); want input, and at least 12 redacted bytes"

export_jsonl "$SID" "$W/s.jsonl"
head -n 1 "$W/s.jsonl" | jq -e '.header.input == true' >/dev/null || fail "the header doesn't say input = true"
rec bytes "$W/s.jsonl" input >"$W/in.bin"
rec bytes "$W/s.jsonl" output >"$W/out.bin"
grep -qaF "echo typed-''$M1" "$W/in.bin" || fail "the typed command isn't in the input records"
grep -qaF "printf 'PASTED-%s\n' $M2" "$W/in.bin" || fail "the pasted command isn't in the input records"
grep -qa $'\r' "$W/in.bin" || fail "no Enter in the input records"
for ((i = 0; i + 4 <= ${#SECRET}; i++)); do
  if grep -qaF "${SECRET:i:4}" "$W/in.bin"; then fail "a piece of the secret (${SECRET:i:4}) is in an input record"; fi
done
for ((i = 0; i < ${#KSECRET}; i++)); do
  rel=$(printf '\e[%d;1:3u' "'${KSECRET:i:1}")
  if grep -qaF "$rel" "$W/in.bin"; then fail "a release of the kitty secret's key ${KSECRET:i:1} is in an input record"; fi
done
redacted=$(jq -s '[.[] | select(.kind? == "redacted") | .bytes] | add // 0' "$W/s.jsonl")
((redacted >= 24)) || fail "the redacted records hold $redacted bytes, fewer than the secrets' 24"

# The cast: i events, and the redaction's marker.
rcli cast export "$SID"
want_rcli cast 0
rec cast "$W/cast.out" "$W/cast.o" >"$W/cast.json" || fail "the cast isn't asciicast v2"
jq -e '(.codes.i // 0) > 0 and any(.markers[]; test("^input redacted \\([0-9]+ bytes?\\)$"))' "$W/cast.json" >/dev/null ||
  fail "the cast has no i events or no redaction marker: $(head -c 400 "$W/cast.json")"

# The secret is nowhere.
no_value "$W/in.bin" "$W/out.bin" "$W/cast.out" "$W/cast.o" "$W/cast.o.i" "$LOG_FILE" "$STATE"
echo "ok: typed and pasted input recorded; a $redacted-byte redaction where the secret was"
