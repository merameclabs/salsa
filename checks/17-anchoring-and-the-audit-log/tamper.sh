#!/usr/bin/env bash
# Gate 17: what the anchors catch, black-box. A recording of at least 4 segments, anchored, on a
# --dev server with a file witness:
# - rewritten with the node's own keys (`salsa-dev rec rewrite`): the recording's own rules alone
#   accept it (a copy in a state directory with the recording key and no anchors verifies complete,
#   and exports the forged text), but `verify` and `export` exit 1 naming a segment and an anchor,
#   the cast endpoint answers 409 recording_invalid (logged), and `anchor verify` names the
#   recording;
# - cut at a segment boundary, and inside its last segment: the same, "the recording ends before
#   segment K";
# - deleted: `anchor verify` and `recording verify` name it missing;
# - each time, the restored file verifies and plays again;
# - the anchor log, with salsa serve stopped:
#   - a root edited, or a line removed: `anchor verify` names the anchor;
#   - rolled back to its first anchor: it passes alone, and fails --witness (an anchor the local log
#     lacks);
#   - removed: the next start backfills, so its first anchor holds the recording at its last segment;
#     the edge logs that the witness holds anchors the log lacks, and the old witness copy now holds
#     two different anchors numbered 1, which --witness reports.
set -euo pipefail
source "$REPO_ROOT/checks/17-anchoring-and-the-audit-log/lib.sh"
trap cleanup17 EXIT

WF=$W/wit/anchors.jsonl
mkdir -p "$W/wit"
rec_serve tam "$(wfile local-file "$WF")"
CFG=$W/tam.toml
term_run s '{"wait_prompt": true}' "$(ty "seq 1 60000; printf 'MARK-%s\n' ORIGINAL")" "$(waitfor MARK-ORIGINAL 30000)" \
  "$(ty exit)" '{"wait_closed": true}'
SID=$(sid_of s)
F=$(rfile "$SID")
until_ok 10 anchored "$SID" || fail "$SID wasn't anchored through its last segment: $(cat "$W/anchored.json" "$W/anchored.err")"
SEGS=$(jq .segments "$W/anchored.json")
((SEGS >= 4)) || fail "the recording has $SEGS segments; the check needs at least 4 (seq 1 60000 is about 340 KB)"
# Not LAST: earlier gates' request helpers (req, rest) set LAST to the last request.
LAST_SEG=$((SEGS - 1))
cp "$F" "$W/orig.rec"

# caught WHAT PATTERN: verify, export, the cast endpoint and anchor verify all refuse the recording.
caught() {
  local what=$1 pat=$2
  rcli "c-$what" verify "$SID"
  want_rcli "c-$what" 1
  grep -qE -- "^salsa recording: $SID: $pat" "$W/c-$what.err" ||
    fail "$what: verify's message doesn't match '$pat': $(cat "$W/c-$what.err")"
  rcli "cj-$what" verify "$SID" --json
  want_rcli "cj-$what" 1
  jq -e '.ok == false and .state == "invalid" and .anchored_segments == null and .anchor == null and .proofs == null
      and (.error | type == "string")' "$W/cj-$what.out" >/dev/null ||
    fail "$what: verify --json printed $(cat "$W/cj-$what.out")"
  rcli "cx-$what" export "$SID" --format jsonl
  want_rcli "cx-$what" 1
  [[ ! -s $W/cx-$what.out ]] || fail "$what: export printed something"
  mark
  req GET "/api/v1/recordings/$SID/cast"
  [[ $HTTP_STATUS == 409 ]] || fail "$what: recording_cast answered $HTTP_STATUS, want 409"
  problem recording_invalid
  jq -e --arg p "$pat" '.detail | test($p)' "$RESP" >/dev/null ||
    fail "$what: the 409's message doesn't match '$pat': $(head -c 300 "$RESP")"
  since_has 'recording invalid' "recording=\"?$SID\"?( |\$)" || fail "$what: no 'recording invalid' line"
  tcli "ca-$what" anchor verify
  want_rc "ca-$what" 1
  grep -qF "recording $SID" "$W/ca-$what.err" || fail "$what: anchor verify doesn't name the recording: $(cat "$W/ca-$what.err")"
}
restored() {
  cp "$W/orig.rec" "$F"
  rcli r verify "$SID"
  want_rcli r 0
  tcli ra anchor verify
  want_rc ra 0
  req GET "/api/v1/recordings/$SID/cast"
  [[ $HTTP_STATUS == 200 ]] || fail "the restored recording's cast answered $HTTP_STATUS"
}

# Rewritten with the node's keys: the recording's own rules alone accept it.
"$DEV" rec rewrite --state-dir "$STATE" --recording "$SID" --replace ORIGINAL 'FORGERY!' >"$W/rw.json" 2>"$W/rw.err" ||
  fail "salsa-dev rec rewrite failed: $(cat "$W/rw.err")"
jq -e --arg id "$SID" --argjson n "$SEGS" '.recording == $id and .segments == $n and .replaced >= 1' "$W/rw.json" >/dev/null ||
  fail "salsa-dev rec rewrite printed $(cat "$W/rw.json")"
S2=$W/noanchors
mkdir -p "$S2/spool" "$S2/keys"
chmod 700 "$S2" "$S2/spool" "$S2/keys"
cp "$STATE/keys/recording.key" "$S2/keys/"
cp "$F" "$S2/spool/"
rc=0
"$SALSA_BIN" recording verify "$SID" --json --state-dir "$S2" >"$W/alone.json" 2>"$W/alone.err" </dev/null || rc=$?
((rc == 0)) && jq -e '.state == "complete" and .anchored_segments == 0 and .anchor == null' "$W/alone.json" >/dev/null ||
  fail "without anchors the rewritten recording should verify complete: exit $rc, $(cat "$W/alone.json" "$W/alone.err")"
"$SALSA_BIN" recording export "$SID" --format jsonl --state-dir "$S2" >"$W/alone.jsonl" 2>"$W/alone-x.err" </dev/null ||
  fail "without anchors the rewritten recording should export: $(cat "$W/alone-x.err")"
# Through a file: grep -q stops reading at the first match (the typed command's echo, early in the
# output), and under pipefail the writer's broken pipe would fail the check.
rec bytes "$W/alone.jsonl" output >"$W/alone.out"
grep -qF 'FORGERY!' "$W/alone.out" || fail "the rewritten recording doesn't hold the forged text"
caught rewrite "segment [0-9]+ isn't the one anchor [0-9]+ holds"
restored

# Cut at a segment boundary, and inside the last segment.
rec tamper "$F" cut-at 2
caught cut-at "the recording ends before segment [0-9]+, which anchor [0-9]+ holds"
restored
rec tamper "$F" cut-last
caught cut-last "the recording ends before segment [0-9]+, which anchor [0-9]+ holds"
restored

# Deleted.
rm "$F"
tcli del anchor verify
want_rc del 1
grep -qE "recording $SID is missing, but anchor [0-9]+ holds its segment $LAST_SEG" "$W/del.err" ||
  fail "anchor verify of a deleted recording: $(cat "$W/del.err")"
rcli delv verify "$SID"
want_rcli delv 1
grep -qE "no recording named $SID, but anchor [0-9]+ holds its segment $LAST_SEG" "$W/delv.err" ||
  fail "recording verify of a deleted recording: $(cat "$W/delv.err")"
restored

# The anchor log, with salsa serve stopped. Anchors are made only when something changed, at most
# one per tick, so the session may fit in one: until the log has the 3 anchors this needs, each CLI
# change (an audit entry) makes one more at the next tick.
while (($(n_anchors) < 3)); do
  before=$(n_anchors)
  tcli more user grant someone@example.test ops
  want_rc more 0
  grew() { (($(n_anchors) > before)); }
  until_ok 8 grew || fail "an audit entry made no anchor within 8 s"
done
salsa_stop || fail "salsa serve didn't stop cleanly"
LOG=$(alog)
N=$(n_anchors)
((N >= 3)) || fail "the log has $N anchors; the check needs at least 3"
cp "$LOG" "$W/alog.bak"
anc same "$LOG" "$WF" --all >/dev/null || fail "the witness file doesn't hold every anchor before the tampering"
flip_root() { # LINE (1-based)
  python3 -I - "$LOG" "$1" <<'PY'
import json
import sys

path, n = sys.argv[1], int(sys.argv[2]) - 1
lines = open(path).read().split("\n")
line = json.loads(lines[n])
root = line["anchor"]["root"]
line["anchor"]["root"] = ("1" if root[0] == "0" else "0") + root[1:]
lines[n] = json.dumps(line, separators=(",", ":"))
open(path, "w").write("\n".join(lines))
PY
}
flip_root 2
tcli ed anchor verify
want_rc ed 1
grep -qE '^salsa anchor: anchor 2: ' "$W/ed.err" || fail "anchor verify of an edited root: $(cat "$W/ed.err")"
cp "$W/alog.bak" "$LOG"
sed -i 2d "$LOG"
tcli rm1 anchor verify
want_rc rm1 1
grep -qE '^salsa anchor: anchor 3: ' "$W/rm1.err" || fail "anchor verify of a removed line: $(cat "$W/rm1.err")"
cp "$W/alog.bak" "$LOG"
tcli ok anchor verify
want_rc ok 0

# Rolled back: passes alone, and fails against the witness.
head -n 1 "$W/alog.bak" >"$LOG"
tcli rb anchor verify
want_rc rb 0
tcli rbw anchor verify --witness "$WF"
want_rc rbw 1
grep -qF 'the witness holds anchor 2, which the local log lacks' "$W/rbw.err" ||
  fail "anchor verify --witness of a rolled-back log: $(cat "$W/rbw.err")"
cp "$W/alog.bak" "$LOG"

# Removed: the next start backfills, and the witness shows the fork.
rm -r "$STATE/anchors"
devserve "$STATE" "$CFG"
first_made() { [[ -s $STATE/anchors/anchors.jsonl ]]; }
until_ok 8 first_made || fail "no anchor within 8 s of a start without anchors/"
head -n 1 "$(alog)" | jq -e --arg id "$SID" --argjson last "$LAST_SEG" \
  '.anchor.seq == 1 and any(.leaves[]; .recording == $id and .index == $last)' >/dev/null ||
  fail "the first anchor after the log was removed doesn't hold $SID at segment $LAST_SEG: $(head -n 1 "$(alog)")"
log_has 'witness holds anchors the anchor log lacks' 'witness="?local-file"?( |$)' "witness_seq=\"?$N\"?( |\$)" ||
  fail "no 'witness holds anchors the anchor log lacks' line for local-file at $N"
forked() {
  tcli fk anchor verify --witness "$WF"
  [[ $RC == 1 ]] && grep -qF 'the witness holds two different anchors numbered 1' "$W/fk.err"
}
until_ok 5 forked || fail "anchor verify --witness doesn't report the fork: $(cat "$W/fk.err")"
echo "ok: rewrites, cuts and deletions caught by the anchors; an edited, rolled-back or remade log caught"
