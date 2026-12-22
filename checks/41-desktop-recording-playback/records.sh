#!/usr/bin/env bash
# Gate 41: the records endpoint (the contract's `recording_records`, which the old page's
# `/api/recordings/ID/records` was) and the pointer and sound records, black-box, with salsa serve
# --dev on gate 38's testenvs (the vnc testenv V as dev-vnc, and the rdp testenv R with --audio as
# dev-rdp), `salsa-dev probe desktop` and `salsa-dev tone`.
# - A dev-vnc session that typed (`--type` moves the pointer to (100, 100) first). GET …/records:
#   200, application/vnd.salsa.records, the summary's keys in order with their values, the records
#   as the JSONL export holds them, a pointer record at (100, 100), the end marker last.
# - from_ms at the duration: at most a cursor and a pointer record, then the Epoch at start_ms, then
#   exactly the whole stream's records from that Epoch. from_ms x, -1 and 2^53 are 400.
# - A recording with a flipped seal byte: 409 recording_invalid naming segment 0, and no record.
# - The audit: a recording.played entry with format records for each 200, none for the 409.
# - A dev-rdp session with a 1 kHz tone: audio records (an OpusFrame without red, seq rising by one,
#   at least 100) and a pointer record at (100, 100).
set -euo pipefail
source "$REPO_ROOT/checks/38-audio-and-datagrams/lib.sh"
source "$REPO_ROOT/checks/41-desktop-recording-playback/lib.sh"
trap cleanup38 EXIT
audio_env

# --- A dev-vnc session, whole ---------------------------------------------------------------------------
desktop vnc dev-vnc --type 'echo recorded-for-playback' --hold-ms 1000
[[ $RC == 0 ]] || fail "the vnc probe exited $RC: $(tail -c 600 "$W/vnc.err")"
VS=$(jq -r .session_id "$W/vnc.json")
wait_for 10 complete_rec "$VS" || fail "dev-vnc's recording isn't complete: $(cat "$W/verify-$VS.json" 2>/dev/null)"
D=$(jq -r .duration_ms "$W/verify-$VS.json")
"$SALSA_BIN" recording export "$VS" --format jsonl --state-dir "$SALSA_STATE" >"$W/vnc.jsonl" 2>"$W/vnc.jsonl.err" ||
  fail "salsa recording export $VS --format jsonl: $(head -c 400 "$W/vnc.jsonl.err")"
records_get full "$VS"
[[ $HTTP_STATUS == 200 ]] || fail "GET …/records: HTTP $HTTP_STATUS: $(head -c 400 "$W/full.body")"
grep -qi '^content-type: application/vnd.salsa.records' "$W/full.headers" ||
  fail "the content type: $(grep -i '^content-type' "$W/full.headers")"
rec_py full "$W/full.body" "$W/vnc.jsonl" "$VS" "$D" dev-vnc

# --- From the duration ------------------------------------------------------------------------------------
records_get tail "$VS" "from_ms=$D"
[[ $HTTP_STATUS == 200 ]] || fail "GET …/records?from_ms=$D: HTTP $HTTP_STATUS: $(head -c 400 "$W/tail.body")"
rec_py tail "$W/tail.body" "$W/full.body" "$D"
for bad in x -1 9007199254740992; do
  records_get bad "$VS" "from_ms=$bad"
  [[ $HTTP_STATUS == 400 ]] || fail "from_ms=$bad: HTTP $HTTP_STATUS, want 400"
  jq -e '.code == "invalid_request"' "$W/bad.body" >/dev/null || fail "from_ms=$bad: $(head -c 300 "$W/bad.body")"
done
echo "ok: from_ms starts at the Epoch of its last frame, and a bad from_ms is 400"

# --- A tampered recording ---------------------------------------------------------------------------------
desktop tam dev-vnc --hold-ms 500
[[ $RC == 0 ]] || fail "the second vnc probe exited $RC: $(tail -c 600 "$W/tam.err")"
TS=$(jq -r .session_id "$W/tam.json")
wait_for 10 complete_rec "$TS" || fail "the second recording isn't complete"
python3 -I - "$SALSA_STATE/spool/$TS.rec" <<'PY' || fail "flipping a seal byte failed"
import sys
p = sys.argv[1]
b = bytearray(open(p, "rb").read())
first = 14 + int.from_bytes(b[10:14], "big")  # past the header
b[first + 4 + 61 + 2] ^= 0x01                  # a byte of segment 0's seal
open(p, "wb").write(b)
PY
records_get refused "$TS"
[[ $HTTP_STATUS == 409 ]] || fail "a tampered recording: HTTP $HTTP_STATUS, want 409"
rec_py refused "$W/refused.body"

# --- The audit --------------------------------------------------------------------------------------------
audited() { [[ $(played_count "$VS" records) == 2 && $(played_count "$TS" records) == 0 ]]; }
wait_for 5 audited || fail "recording.played with format records: $(played_count "$VS" records) for $VS (want 2), $(played_count "$TS" records) for $TS (want 0)"
echo "ok: each 200 is audited as recording.played (records), and the 409 isn't"

# --- A dev-rdp session's sound and pointer ----------------------------------------------------------------
# 4 s of tone, about 200 frames, of which the session hears at least half.
tone --hz 1000 --ms 4000
desktop rdp dev-rdp --type 'echo rdp-recorded' --hold-ms 4000
[[ $RC == 0 ]] || fail "the rdp probe exited $RC: $(tail -c 600 "$W/rdp.err")"
RS=$(jq -r .session_id "$W/rdp.json")
wait_for 10 complete_rec "$RS" || fail "dev-rdp's recording isn't complete"
"$SALSA_BIN" recording export "$RS" --format jsonl --state-dir "$SALSA_STATE" >"$W/rdp.jsonl" 2>"$W/rdp.jsonl.err" ||
  fail "salsa recording export $RS --format jsonl: $(head -c 400 "$W/rdp.jsonl.err")"
rec_py sound "$W/rdp.jsonl"
echo ok
