#!/usr/bin/env bash
# Gate 16: capture, the spool and the CLI, black-box, on salsa serve --dev and the test sshd.
# - A terminal session through the probe: the spool (0700) and its file (0600), no .tmp left, and no
#   recorded text in the file's bytes.
# - `salsa recording list` (text and --json), `verify` (text and --json): complete.
# - The JSONL: the exact header (keys in order, values), `opened` before any output, the output, a
#   resize to 100×30, no input record (input is off), and `end` (exit, status 0) last.
# - The cast: its header line, events in time order, an r event, and the output's text.
# - The recording key: keys/recording.key 0600, `keys ready` with recording_kek, the header's kek,
#   the same id after a restart; two recordings' wrapped keys differ. `recording started` and
#   `recording ended` are logged.
# - Refused at start, naming the path: a key file open to others, a key file that isn't one, and a
#   spool directory open to others. [recording]'s rules, naming the key.
# - The CLI's errors: an unknown id, a malformed id, an unknown format (exit 2), and a state
#   directory with no recording key (list works without it).
set -euo pipefail
source "$REPO_ROOT/checks/16-terminal-recording-and-playback/lib.sh"
trap cleanup16 EXIT

mode() { stat -c %a "$1"; }

rec_serve cap
S1=$STATE
[[ $(mode "$S1/spool") == 700 ]] || fail "spool/ has mode $(mode "$S1/spool"), want 700"
[[ $(mode "$S1/keys/recording.key") == 600 ]] ||
  fail "keys/recording.key has mode $(mode "$S1/keys/recording.key"), want 600"
grep -qxE '[A-Za-z0-9_-]{43}' "$S1/keys/recording.key" && [[ $(wc -l <"$S1/keys/recording.key") == 1 ]] ||
  fail "keys/recording.key isn't one line of 43 base64url characters"
KEK=$(grep 'keys ready' "$LOG_FILE" | grep -o 'rk-[0-9a-f]\{16\}' | head -n 1)
[[ -n $KEK ]] || fail "no 'keys ready' line with recording_kek: $(grep 'keys ready' "$LOG_FILE" || true)"

# One session: a marker, a resize, then exit.
term_run s1 '{"wait_prompt": true}' "$(ty "printf 'CAPTURE-%s\n' OK")" "$(waitfor CAPTURE-OK)" \
  '{"resize": [100, 30]}' "$(ty "stty size")" "$(waitfor "30 100")" "$(ty exit)" '{"wait_closed": true}'
SID=$(sid_of s1)
F=$(rfile "$SID")
complete() {
  rcli v1 verify "$SID" --json
  [[ $RC == 0 ]] && jq -e '.state == "complete"' "$W/v1.out" >/dev/null
}
until_ok 10 complete || fail "the recording of $SID wasn't complete within 10 s of the exit: $(cat "$W/v1.out" "$W/v1.err")"

# The files.
[[ $(mode "$F") == 600 ]] || fail "$F has mode $(mode "$F"), want 600"
# find, not compgen: the dev shell's bash is built without it, and the test would pass unchecked.
hidden=$(find "$S1/spool" -mindepth 1 -maxdepth 1 -name '.*' -print)
[[ -z $hidden ]] || fail "the spool holds hidden files: $hidden"
if grep -qaF -e CAPTURE -e 'stty size' "$F"; then fail "$F holds recorded text in the clear"; fi

# list.
rcli list list --json
want_rcli list 0
jq -e --arg id "$SID" --argjson size "$(stat -c %s "$F")" '(keys == ["recordings"]) and (.recordings | length == 1)
    and (.recordings[0] | (keys_unsorted == ["id", "kind", "target", "principal", "started_at", "duration_ms",
      "state", "bytes", "error"]) and .id == $id and .kind == "terminal" and .target == "dev-ssh"
      and .principal == "dev" and (.started_at | test("^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$"))
      and .duration_ms > 0 and .state == "complete" and .bytes == $size and .error == null)' "$W/list.out" >/dev/null ||
  fail "salsa recording list --json printed $(head -c 600 "$W/list.out")"
rcli listt list
want_rcli listt 0
head -n 1 "$W/listt.out" | grep -qE '^ID +KIND +TARGET +PRINCIPAL +STARTED +DURATION +STATE +SIZE' ||
  fail "salsa recording list's table has no header: $(head -n 2 "$W/listt.out")"
grep -E "^$SID " "$W/listt.out" | grep -q complete || fail "salsa recording list doesn't show $SID complete"

# verify, with anchored_segments, anchor and proofs before error.
jq -e --arg id "$SID" '(keys_unsorted == ["id", "ok", "state", "segments", "records", "output_bytes", "input_bytes",
    "redacted_bytes", "duration_ms", "torn_tail_bytes", "anchored_segments", "anchor", "proofs", "error"])
    and .id == $id and .ok == true
    and .state == "complete" and .segments >= 1 and .records >= 4 and .output_bytes > 0 and .input_bytes == 0
    and .redacted_bytes == 0 and .torn_tail_bytes == 0 and .error == null' "$W/v1.out" >/dev/null ||
  fail "salsa recording verify --json printed $(cat "$W/v1.out")"
rcli vt verify "$SID"
want_rcli vt 0
grep -qxE "$SID: complete: [0-9]+ segments, [0-9]+ records, [0-9.]+ s" "$W/vt.out" ||
  fail "salsa recording verify printed '$(cat "$W/vt.out")'"

# The JSONL export.
export_jsonl "$SID" "$W/s1.jsonl"
head -n 1 "$W/s1.jsonl" | jq -e --arg id "$SID" --arg user "$SSHD_USER" --arg kek "$KEK" '.header |
    (keys_unsorted == ["recording", "kind", "target", "ssh_user", "principal", "started_at", "cols", "rows", "mode",
      "input", "freeze_after_s", "key"]) and .recording == $id and .kind == "terminal" and .target == "dev-ssh"
    and .ssh_user == $user and .principal == "dev" and .cols == 80 and .rows == 24 and .mode == "best_effort"
    and .input == false and .freeze_after_s == 30 and (.key | keys_unsorted == ["alg", "kek", "wrapped"])
    and .key.alg == "A256GCM" and .key.kek == $kek and (.key.wrapped | test("^[A-Za-z0-9_-]{80}$"))' >/dev/null ||
  fail "the export's header line is $(head -n 1 "$W/s1.jsonl" | head -c 600)"
tail -n 1 "$W/s1.jsonl" | jq -e '.end | .state == "complete" and .torn_tail_bytes == 0' >/dev/null ||
  fail "the export's last line is $(tail -n 1 "$W/s1.jsonl")"
mapfile -t kinds < <(rec kinds "$W/s1.jsonl")
[[ ${kinds[0]} == event:opened ]] || fail "the first record is ${kinds[0]}, not the opened event"
[[ ${kinds[-1]} == event:end ]] || fail "the last record is ${kinds[-1]}, not the end event"
for k in input redacted; do
  if printf '%s\n' "${kinds[@]}" | grep -qx "$k"; then fail "input is off, but the recording has $k records"; fi
done
sed '1d;$d' "$W/s1.jsonl" | tail -n 1 | jq -e '.kind == "event" and .event == "end" and .reason == "exit"
    and .exit_status == 0' >/dev/null || fail "the end event is $(sed '1d;$d' "$W/s1.jsonl" | tail -n 1)"
jq -e 'select(.kind? == "resize") | select(.cols == 100 and .rows == 30)' "$W/s1.jsonl" >/dev/null ||
  fail "no resize record to 100x30"
rec bytes "$W/s1.jsonl" output >"$W/s1.out.bin"
grep -qaF CAPTURE-OK "$W/s1.out.bin" && grep -qaF '30 100' "$W/s1.out.bin" ||
  fail "the recorded output lacks CAPTURE-OK or '30 100'"

# The cast.
rcli cast export "$SID"
want_rcli cast 0
rec cast "$W/cast.out" "$W/s1.o" >"$W/cast.json" || fail "the cast isn't asciicast v2: $(head -c 400 "$W/cast.out")"
started=$(head -n 1 "$W/s1.jsonl" | jq -r '.header.started_at | fromdateiso8601')
jq -e --arg t "dev-ssh · $SID" --argjson ts "$started" '(.header | keys_unsorted == ["version", "width", "height",
    "timestamp", "title", "env"]) and .header.version == 2 and .header.width == 80 and .header.height == 24
    and .header.timestamp == $ts and .header.title == $t and .header.env == {"TERM": "xterm-256color"}
    and .sorted and (.resizes | index("100x30") != null) and (.codes.i // 0) == 0' "$W/cast.json" >/dev/null ||
  fail "the cast's summary is $(cat "$W/cast.json")"
grep -qF CAPTURE-OK "$W/s1.o" || fail "the cast's output text lacks CAPTURE-OK"

# Logs.
log_has 'recording started' "recording=\"?$SID\"?( |\$)" 'target="?dev-ssh"?( |$)' 'mode="?best_effort"?( |$)' \
  'input="?false"?( |$)' || fail "no 'recording started' line for $SID"
log_has 'recording ended' 'complete="?true"?( |$)' || fail "no 'recording ended' line with complete=true"

# A second recording: its own data key, under the same recording key.
term_run s2 '{"wait_prompt": true}'
SID2=$(sid_of s2)
until_ok 10 test -s "$(rfile "$SID2")" || fail "no recording file for $SID2"
w1=$(head -n 1 "$W/s1.jsonl" | jq -r .header.key.wrapped)
export_jsonl "$SID2" "$W/s2.jsonl"
w2=$(head -n 1 "$W/s2.jsonl" | jq -r .header.key.wrapped)
k2=$(head -n 1 "$W/s2.jsonl" | jq -r .header.key.kek)
[[ $w1 != "$w2" && $k2 == "$KEK" ]] || fail "two recordings share a wrapped key, or use different recording keys"

# A restart keeps the recording key, and the recordings.
sum=$(sha256sum <"$F")
salsa_stop || fail "salsa serve didn't stop cleanly"
devserve "$S1" "$W/cap.toml"
grep 'keys ready' "$LOG_FILE" | grep -q "$KEK" || fail "after a restart, keys ready doesn't name $KEK"
[[ $(sha256sum <"$F") == "$sum" ]] || fail "a restart changed $F"
rcli v2 verify "$SID"
want_rcli v2 0
salsa_stop || fail "salsa serve didn't stop cleanly"

# Refused at start: salsa serve exits non-zero before it listens, naming the path.
refuses() { # NAME STATE CONFIG PATTERN...
  local name=$1 state=$2 cfg=$3 rc=0 p
  shift 3
  timeout 15 "$SALSA_BIN" serve --dev --listen 127.0.0.1:0 --state-dir "$state" --web-root "$REPO_ROOT/web/dist" \
    --config "$cfg" >"$W/$name.serve.out" 2>"$W/$name.serve.err" </dev/null || rc=$?
  [[ $rc != 0 && $rc != 124 ]] || fail "$name: salsa serve exited $rc; want it to refuse to start"
  if jq -e 'select(.event? == "listening")' "$W/$name.serve.out" >/dev/null 2>&1; then
    fail "$name: salsa serve listened before it failed"
  fi
  for p in "$@"; do
    grep -q -- "$p" "$W/$name.serve.err" || fail "$name: salsa serve's error doesn't match $p: $(tail -c 400 "$W/$name.serve.err")"
  done
}
chmod 644 "$S1/keys/recording.key"
refuses key-mode "$S1" "$W/cap.toml" "$S1/keys/recording.key" 'chmod 600'
chmod 600 "$S1/keys/recording.key"
chmod 755 "$S1/spool"
refuses spool-mode "$S1" "$W/cap.toml" "$S1/spool" 'chmod 700'
chmod 700 "$S1/spool"
S3=$W/badkey
mkdir -p "$S3/keys"
chmod 700 "$S3/keys"
(umask 077 && printf 'not-a-key\n' >"$S3/keys/recording.key")
refuses key-garbage "$S3" "$W/cap.toml" "$S3/keys/recording.key" 'not a recording key'
for bad in 'mode = "sometimes"|mode' 'input = "yes"|input' 'freeze_after_s = 4|freeze_after_s' \
  'freeze_after_s = 301|freeze_after_s' 'colour = 1|colour'; do
  toml=${bad%%|*} key=${bad##*|}
  printf '[recording]\n%s\n' "$toml" >"$W/bad.toml"
  mkdir -p "$W/cfg-$key"
  refuses "config-$key" "$W/cfg-$key" "$W/bad.toml" '\[recording\]' "$key"
done

# The CLI's errors.
rcli unknown verify s-000000000000000000000000
want_rcli unknown 1
grep -qF 'no recording named s-000000000000000000000000' "$W/unknown.err" ||
  fail "an unknown id: $(cat "$W/unknown.err")"
rcli malformed verify nope
want_rcli malformed 1
grep -qF 'the recording id must match' "$W/malformed.err" || fail "a malformed id: $(cat "$W/malformed.err")"
rcli badfmt export "$SID" --format webm
want_rcli badfmt 2
S4=$W/nokey
mkdir -p "$S4/spool"
chmod 700 "$S4/spool"
cp "$F" "$S4/spool/"
"$SALSA_BIN" recording list --json --state-dir "$S4" >"$W/nokey-list.out" 2>"$W/nokey-list.err" ||
  fail "salsa recording list needs no key, but failed: $(cat "$W/nokey-list.err")"
jq -e --arg id "$SID" '.recordings[0].id == $id' "$W/nokey-list.out" >/dev/null || fail "list without a key: $(cat "$W/nokey-list.out")"
rc=0
"$SALSA_BIN" recording verify "$SID" --state-dir "$S4" >"$W/nokey.out" 2>"$W/nokey.err" || rc=$?
[[ $rc == 1 ]] && grep -qF "$S4/keys/recording.key" "$W/nokey.err" && grep -qF 'salsa serve makes' "$W/nokey.err" ||
  fail "verify without a recording key exited $rc: $(cat "$W/nokey.err")"
echo "ok: $SID recorded, listed, verified and exported; the recording key $KEK kept across a restart"
