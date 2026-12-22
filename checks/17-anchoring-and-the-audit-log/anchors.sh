#!/usr/bin/env bash
# Gate 17: anchoring, black-box, on a --dev server with a file witness.
# - At start: keys/anchor.key (0600); `keys ready`'s anchor_kid is the id anchor.py derives from the
#   key; anchors/ (0700); `anchoring started`, with one witness.
# - Two sessions: each recording is anchored through its last segment within 8 s of its session's
#   end. `salsa recording verify` says so: its second line, and its JSON's anchored_segments, anchor
#   and proofs, which anchor.py checks against the log and the file. anchors.jsonl is 0600.
# - anchor.py's own check of every anchor: the keys, the 138-byte message, the chain, the Ed25519
#   signature, the RFC 9162 root, the leaves, the monotonic rules. The newest anchor holds the audit
#   log's head.
# - Once settled, an idle server makes no anchor for 12 s; a CLI change (an audit entry) then makes
#   one with no leaf and a newer audit_seq.
# - The witness file holds every anchor, equal to the log's. `salsa anchor status --json`'s exact
#   shape; `salsa anchor verify`, text and JSON, with and without --witness.
# - A restart keeps the anchor key, removes a torn final line (logged), and continues the chain; a
#   damaged line stops salsa serve before it listens, naming anchors.jsonl.
set -euo pipefail
source "$REPO_ROOT/checks/17-anchoring-and-the-audit-log/lib.sh"
trap cleanup17 EXIT

mode() { stat -c %a "$1"; }
WF=$W/wit/anchors.jsonl
mkdir -p "$W/wit"
rec_serve anc "$(wfile local-file "$WF")"
CFG=$W/anc.toml
has_all() { anc same "$(alog)" "$1" --all >"$W/same.json" 2>"$W/same.err"; }

# The key and the directory.
K=$STATE/keys/anchor.key
[[ -f $K ]] || fail "$K is missing after salsa serve started"
[[ $(mode "$K") == 600 ]] || fail "$K has mode $(mode "$K"), want 600"
KID=$(anc kid "$STATE") || fail "anchor.py can't read $K"
log_has 'keys ready' "anchor_kid=\"?$KID\"?( |\$)" ||
  fail "keys ready doesn't name anchor_kid $KID: $(grep 'keys ready' "$LOG_FILE" || true)"
[[ -d $STATE/anchors && $(mode "$STATE/anchors") == 700 ]] || fail "$STATE/anchors is missing, or isn't 0700"
until_ok 5 log_has 'anchoring started' 'witnesses="?1"?( |$)' || fail "no 'anchoring started' line with one witness"

# Two sessions, each anchored through its last segment within 8 s of its end.
session() { # NAME MARKER
  term_run "$1" '{"wait_prompt": true}' "$(ty "seq 1 3000; printf '$2-%s\n' DONE")" "$(waitfor "$2-DONE" 20000)" \
    "$(ty exit)" '{"wait_closed": true}'
}
anchored_soon() { # NAME OUT
  local sid t0 d
  sid=$(sid_of "$1")
  t0=$(stamp)
  until_ok 10 anchored "$sid" ||
    fail "$sid wasn't anchored through its last segment: $(cat "$W/anchored.json" "$W/anchored.err")"
  d=$(ms_since "$t0")
  ((d <= 8000)) || fail "$sid was anchored through its last segment $d ms after its session closed; want at most 8000"
  cp "$W/anchored.json" "$2"
}
session s1 ONE
anchored_soon s1 "$W/v1.json"
session s2 TWO
anchored_soon s2 "$W/v2.json"
SID1=$(sid_of s1)
SID2=$(sid_of s2)
[[ $(mode "$(alog)") == 600 ]] || fail "$(alog) has mode $(mode "$(alog)"), want 600"

# verify's JSON, its proofs and its second line.
for n in 1 2; do
  sid=$(sid_of "s$n")
  jq -e --arg id "$sid" '(keys_unsorted == ["id", "ok", "state", "segments", "records", "output_bytes", "input_bytes",
      "redacted_bytes", "duration_ms", "torn_tail_bytes", "anchored_segments", "anchor", "proofs", "error"])
      and .id == $id and .ok == true and .state == "complete" and .anchored_segments == .segments
      and (.anchor | type == "number") and (.proofs | length >= 1) and .error == null' "$W/v$n.json" >/dev/null ||
    fail "salsa recording verify --json printed $(cat "$W/v$n.json")"
  anc proofs "$STATE" "$sid" "$W/v$n.json" >/dev/null || fail "verify's proofs for $sid don't hold"
done
rcli vt verify "$SID1"
want_rcli vt 0
grep -qxE "$SID1: complete: [0-9]+ segments, [0-9]+ records, [0-9.]+ s" "$W/vt.out" ||
  fail "verify's first line: $(cat "$W/vt.out")"
n=$(jq .segments "$W/v1.json")
a=$(jq .anchor "$W/v1.json")
grep -qxF "$SID1: anchored: $n of $n segments, by anchor $a" "$W/vt.out" || fail "verify's second line: $(cat "$W/vt.out")"

# Settle (the sessions' audit entries may make one more anchor), then stay idle for 12 s.
settled() {
  local n
  n=$(n_anchors)
  sleep 6
  [[ $(n_anchors) == "$n" ]]
}
until_ok 20 settled || fail "the anchor log kept growing on an idle server"
N=$(n_anchors)
sleep 12
[[ $(n_anchors) == "$N" ]] || fail "an idle server made $(($(n_anchors) - N)) anchors in 12 s"

# anchor.py's own check of every anchor, and the newest leaves are what verify reported.
anc check-log "$STATE" >"$W/check.json" || fail "anchor.py rejects the anchor log"
jq -e --arg kid "$KID" --argjson n "$N" --arg a "$SID1" --arg b "$SID2" --slurpfile v1 "$W/v1.json" \
  --slurpfile v2 "$W/v2.json" '.kid == $kid and .anchors == $n
    and .newest[$a] == [$v1[0].anchor, $v1[0].segments - 1, $v1[0].proofs[-1].segment]
    and .newest[$b] == [$v2[0].anchor, $v2[0].segments - 1, $v2[0].proofs[-1].segment]' "$W/check.json" >/dev/null ||
  fail "the log's newest leaves aren't what verify reported: $(cat "$W/check.json")"
anc audit-check "$STATE/salsa.db" >"$W/audit.json" || fail "anchor.py rejects the audit log"
jq -e --slurpfile c "$W/check.json" '.last_seq >= 4 and .last_seq == $c[0].audit_seq and .last_hash == $c[0].audit_hash' \
  "$W/audit.json" >/dev/null || fail "the newest anchor doesn't hold the audit log's head: $(cat "$W/audit.json")"

# The witness holds every anchor; status and verify say so.
until_ok 5 has_all "$WF" || fail "the witness file doesn't hold every anchor: $(cat "$W/same.err")"
tcli st anchor status --json
want_rc st 0
jq -e --arg kid "$KID" --arg wf "$WF" --argjson n "$N" '(keys_unsorted == ["last_seq", "last_time_ms", "kid", "witnesses"])
    and .last_seq == $n and .kid == $kid and (.last_time_ms | type == "number") and (.witnesses | length == 1)
    and (.witnesses[0] | (keys_unsorted == ["name", "kind", "target", "delivered", "lag_ms", "error"])
      and .name == "local-file" and .kind == "file" and .target == $wf and .delivered == $n and .lag_ms == 0
      and .error == null)' "$W/st.out" >/dev/null || fail "salsa anchor status --json printed $(cat "$W/st.out")"
tcli stt anchor status
want_rc stt 0
grep -qE "^anchors: $N, the newest at " "$W/stt.out" && grep -qF 'witness local-file (file ' "$W/stt.out" ||
  fail "salsa anchor status printed $(cat "$W/stt.out")"
tcli av anchor verify
want_rc av 0
grep -qxE "anchors 1–$N: ok: [0-9]+ recordings, audit entries 1–[0-9]+" "$W/av.out" ||
  fail "salsa anchor verify printed $(cat "$W/av.out" "$W/av.err")"
tcli avj anchor verify --json
want_rc avj 0
jq -e --argjson n "$N" '(keys_unsorted == ["ok", "last_seq", "recordings", "audit_seq", "witness", "errors"])
    and .ok == true and .last_seq == $n and .recordings >= 2 and .audit_seq >= 4 and .witness == null and .errors == []' \
  "$W/avj.out" >/dev/null || fail "salsa anchor verify --json printed $(cat "$W/avj.out")"
tcli avw anchor verify --witness "$WF" --json
want_rc avw 0
jq -e --argjson n "$N" '.ok == true and .witness == {"last_seq": $n, "repeats": 0}' "$W/avw.out" >/dev/null ||
  fail "salsa anchor verify --witness --json printed $(cat "$W/avw.out")"

# A CLI change is an audit entry, which makes an anchor with no leaf.
a0=$(last_anchor .anchor.audit_seq)
tcli grant user grant someone@example.test ops
want_rc grant 0
more() { (($(n_anchors) > N)); }
until_ok 7 more || fail "an audit entry made no anchor within 7 s"
last_anchor ".anchor.size == 0 and .leaves == [] and .anchor.audit_seq > $a0" >/dev/null ||
  fail "the anchor after a CLI change: $(tail -n 1 "$(alog)")"

# A restart: the same key; a torn final line, as a crash leaves, removed; the chain continues.
N=$(n_anchors)
salsa_stop || fail "salsa serve didn't stop cleanly"
printf '{"anchor":{"v":1,"seq":' >>"$(alog)"
devserve "$STATE" "$CFG"
log_has 'keys ready' "anchor_kid=\"?$KID\"?( |\$)" || fail "after a restart, keys ready doesn't name $KID"
log_has 'anchor log torn line removed' 'bytes=' || fail "no 'anchor log torn line removed' line"
[[ -z $(tail -c 1 "$(alog)") && $(n_anchors) == "$N" ]] ||
  fail "after the restart the log has $(n_anchors) lines (want $N), or doesn't end with a newline"
session s3 THREE
SID3=$(sid_of s3)
until_ok 10 anchored "$SID3" || fail "after the restart, $SID3 wasn't anchored: $(cat "$W/anchored.json" "$W/anchored.err")"
anc check-log "$STATE" >"$W/check2.json" || fail "anchor.py rejects the anchor log after the restart"
jq -e --argjson n "$N" --arg c "$SID3" '.anchors > $n and .newest[$c][0] > $n' "$W/check2.json" >/dev/null ||
  fail "after the restart the chain didn't continue: $(cat "$W/check2.json")"
until_ok 5 has_all "$WF" || fail "after the restart the witness file doesn't hold every anchor: $(cat "$W/same.err")"

# A damaged line stops salsa serve before it listens.
salsa_stop || fail "salsa serve didn't stop cleanly"
cp "$(alog)" "$W/alog.bak"
python3 -I - "$(alog)" <<'PY'
import json
import sys

path = sys.argv[1]
lines = open(path).read().split("\n")
line = json.loads(lines[0])
root = line["anchor"]["root"]
line["anchor"]["root"] = ("1" if root[0] == "0" else "0") + root[1:]
lines[0] = json.dumps(line, separators=(",", ":"))
open(path, "w").write("\n".join(lines))
PY
refuses damaged "$STATE" "$CFG" 'anchors\.jsonl' 'anchor 2' 'damaged'
cp "$W/alog.bak" "$(alog)"
echo "ok: $N+ anchors, signed by $KID, chained, witnessed; restarts continue the chain; a damaged log stops the server"
