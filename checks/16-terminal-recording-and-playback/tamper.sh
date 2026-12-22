#!/usr/bin/env bash
# Gate 16: tamper detection within a recording, black-box. A complete recording of several segments
# is changed in place, then restored:
# - each of these makes `salsa recording verify` exit 1 naming the segment (or the end), `export`
#   print nothing, and `recording_cast` answer 409 recording_invalid, logged: a bit
#   flipped in a seal, an index and a prev; the header's JSON changed (segment 0 no longer follows
#   it); a segment removed, two swapped, one duplicated; bytes after the last segment;
# - a cut inside the last segment reads as incomplete, with torn_tail_bytes > 0, and a cut at a
#   segment boundary as incomplete: neither is complete. The anchors catch both: the check waits
#   until the recording is anchored before it changes the file (so the anchorer never reads a
#   changed file), each cut then reads as invalid, naming the anchor, and a copy in a state
#   directory without anchors reads as incomplete;
# - the restored file verifies complete again, and its cast is 200.
set -euo pipefail
source "$REPO_ROOT/checks/16-terminal-recording-and-playback/lib.sh"
trap cleanup16 EXIT

rec_serve tam
term_run s '{"wait_prompt": true}' "$(ty "seq 1 60000; printf 'SEQ-%s\n' DONE")" "$(waitfor SEQ-DONE 30000)" \
  "$(ty exit)" '{"wait_closed": true}'
SID=$(sid_of s)
F=$(rfile "$SID")
complete() {
  rcli v verify "$SID" --json
  [[ $RC == 0 ]] && jq -e '.state == "complete"' "$W/v.out" >/dev/null
}
until_ok 10 complete || fail "the recording of $SID wasn't complete within 10 s of the exit: $(cat "$W/v.out" "$W/v.err")"
anchored_all() {
  rcli v verify "$SID" --json
  [[ $RC == 0 ]] && jq -e '.state == "complete" and .anchored_segments == .segments' "$W/v.out" >/dev/null
}
until_ok 10 anchored_all || fail "the recording of $SID wasn't anchored within 10 s: $(cat "$W/v.out" "$W/v.err")"
rec segments "$F" >"$W/segments.jsonl"
n=$(jq -s '[.[] | select(.index != null)] | length' "$W/segments.jsonl")
((n >= 4)) || fail "the recording has $n segments; the check needs at least 4 (seq 1 60000 is about 340 KB)"
jq -s -e '.[-2].flags == 1 and ([.[] | select(.index != null) | .flags] | .[:-1] | all(. == 0))' "$W/segments.jsonl" \
  >/dev/null || fail "only the final segment should have the last flag: $(cat "$W/segments.jsonl")"
cp "$F" "$W/orig.rec"

# tampered OP K WHERE: the change makes verify, export and the cast endpoint refuse the recording.
tampered() {
  local op=$1 k=$2 where=$3
  cp "$W/orig.rec" "$F"
  if [[ -n $k ]]; then rec tamper "$F" "$op" "$k"; else rec tamper "$F" "$op"; fi
  rcli "t-$op" verify "$SID"
  want_rcli "t-$op" 1
  grep -qF -- "$where" "$W/t-$op.err" || fail "$op $k: verify's message doesn't name '$where': $(cat "$W/t-$op.err")"
  rcli "tj-$op" verify "$SID" --json
  want_rcli "tj-$op" 1
  jq -e '.ok == false and .state == "invalid" and (.error | type == "string" and length > 0)' "$W/tj-$op.out" >/dev/null ||
    fail "$op $k: verify --json printed $(cat "$W/tj-$op.out")"
  rcli "te-$op" export "$SID" --format jsonl
  want_rcli "te-$op" 1
  [[ ! -s $W/te-$op.out ]] || fail "$op $k: export printed something for an invalid recording"
  mark
  req GET "/api/v1/recordings/$SID/cast"
  [[ $HTTP_STATUS == 409 ]] || fail "$op $k: recording_cast answered $HTTP_STATUS, want 409"
  problem recording_invalid
  since_has 'recording invalid' "recording=\"?$SID\"?( |\$)" || fail "$op $k: no 'recording invalid' line"
}
tampered flip-seal 1 "segment 1:"
tampered flip-index 2 "segment 2:"
tampered flip-prev 1 "segment 1:"
tampered edit-header "" "segment 0:"
tampered remove 1 "segment 1:"
tampered swap 1 "segment 1:"
tampered dup 1 "segment 2:"
tampered append "" "data after the last segment"

# Cuts: never complete. In the state directory the anchors refuse them; a copy in a state directory
# with the recording key and no anchors reads as incomplete.
NA=$W/noanchors
mkdir -p "$NA/spool" "$NA/keys"
chmod 700 "$NA" "$NA/spool" "$NA/keys"
cp "$STATE/keys/recording.key" "$NA/keys/"
cut_read() { # NAME WANT: the anchors' refusal here, and WANT (a jq filter) without anchors
  local rc=0
  rcli "$1" verify "$SID" --json
  [[ $RC == 1 ]] && jq -e '.ok == false and .state == "invalid"
      and (.error | test("the recording ends before segment [0-9]+, which anchor [0-9]+ holds"))' "$W/$1.out" >/dev/null ||
    fail "$1: with anchors, verify exited $RC and printed $(cat "$W/$1.out")"
  cp "$F" "$NA/spool/"
  "$SALSA_BIN" recording verify "$SID" --json --state-dir "$NA" >"$W/$1.na" 2>"$W/$1.na.err" </dev/null || rc=$?
  ((rc == 0)) && jq -e "$2" "$W/$1.na" >/dev/null || fail "$1: without anchors, verify exited $rc and printed $(cat "$W/$1.na")"
}
cp "$W/orig.rec" "$F"
rec tamper "$F" cut-last
cut_read cut '.ok == true and .state == "incomplete" and .torn_tail_bytes > 0'
cp "$W/orig.rec" "$F"
rec tamper "$F" cut-at 2
cut_read cutb '.ok == true and .state == "incomplete" and .torn_tail_bytes == 0 and .segments == 2'

# Restored, it verifies and plays.
cp "$W/orig.rec" "$F"
until_ok 2 complete || fail "the restored recording doesn't verify: $(cat "$W/v.out" "$W/v.err")"
req GET "/api/v1/recordings/$SID/cast"
[[ $HTTP_STATUS == 200 ]] || fail "the restored recording's cast answered $HTTP_STATUS"
echo "ok: 8 kinds of tampering caught in a $n-segment recording; cuts read as incomplete"
