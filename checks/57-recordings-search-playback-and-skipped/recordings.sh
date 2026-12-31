#!/usr/bin/env bash
# Gate 57: the recordings' operations, black-box, in --dev, with gate 18's helpers. --dev's browser
# (a same-origin request with no credentials) reads every recording.
# - A probe floods `seq 1 300000` on dev-ssh and holds its session open (the flood makes gaps):
#   recording_lines gives the newest gap's lines page by page, exactly the numbers before the line
#   below its marker; its bad queries are 400 naming the parameter; the list says the session is
#   live.
# - A short terminal session (REC57-OK) and an agent session (a job printing AGENT57):
#   - the list's items have exactly ITEM's members, newest first, verification null; each
#     filter (kind, target, q, principal, since, until) finds what it should; a limit of 1 walks
#     every item once by its cursor; each bad parameter is 400 naming it, a cursor with other
#     filters included;
#   - recording_get: its verification ok, then anchored (anchors come every 5 s); a query is 400; an
#     unknown or malformed id is 404;
#   - recording_cast: application/x-asciicast, its attachment name, no-store, a version 2 first line
#     with the output; recording_records: application/vnd.salsa.records, the summary naming the
#     recording; a bad from_ms is 400; recording_lines of an ended and of an agent's session: 409
#     history_unavailable;
#   - a seal byte flipped: recording_get answers ok false naming segment 0, cast and records 409
#     recording_invalid; put back, it verifies again;
#   - the audit log has one recording.played for each 200 of cast, records and lines, with its
#     format, and none for a refusal.
# - me.auditor is true for --dev's browser; a cross-site request and a foreign Origin are 403.
set -euo pipefail
source "$REPO_ROOT/checks/18-agent-recordings-and-history/lib.sh"
trap cleanup18 EXIT

FLOOD="seq 1 300000; printf 'X-%s\n' DONE"
HOLD='{"sleep_ms": 180000}'
ZERO="s-000000000000000000000000"
SO=(-H 'Sec-Fetch-Site: same-origin')
ITEM='["id", "kind", "target", "principal", "who", "started_at", "duration_ms", "state", "bytes", "verification"]'
VERIF='["ok", "error", "segments", "anchored_segments", "anchor"]'
LINES='["recording", "first", "count", "lines", "complete"]'

v1() { # NAME PATH [CURL ARGS...]: GET /api/v1PATH as --dev's browser; $W/NAME.body and $W/NAME.hdrs
  local name=$1 p=$2
  shift 2
  LAST="GET /api/v1$p ($name)"
  HTTP_STATUS=$(curl -sS -k -o "$W/$name.body" -D "$W/$name.hdrs" -w '%{http_code}' "${SO[@]}" "$@" \
    "$BASE/api/v1$p") || fail "curl $LAST failed"
}
hdr() { grep -i "^$2:" "$W/$1.hdrs" | head -n 1 | cut -d: -f2- | sed 's/^ *//' | tr -d '\r'; }
ok() { # NAME: 200 with no-store
  [[ $HTTP_STATUS == 200 ]] || fail "$LAST answered $HTTP_STATUS: $(head -c 400 "$W/$1.body")"
  [[ $(hdr "$1" cache-control) == *no-store* ]] || fail "$LAST: Cache-Control '$(hdr "$1" cache-control)'"
}
problem() { # NAME STATUS CODE [POINTER]
  [[ $HTTP_STATUS == "$2" ]] || fail "$LAST answered $HTTP_STATUS, want $2: $(head -c 400 "$W/$1.body")"
  [[ $(hdr "$1" content-type) == application/problem+json* ]] ||
    fail "$LAST: Content-Type '$(hdr "$1" content-type)', want application/problem+json"
  jq -e --arg c "$3" --argjson s "$2" --arg p "${4:-}" '.status == $s and .code == $c and .retryable == false
      and ($p == "" or any(.errors[]?; .name == $p))' "$W/$1.body" >/dev/null ||
    fail "$LAST: not a $2 $3 problem${4:+ naming $4}: $(head -c 400 "$W/$1.body")"
}
bj() { # NAME WHAT [JQ ARGS...] FILTER: the body of NAME through jq -e
  local name=$1 what=$2
  shift 2
  jq -e "$@" "$W/$name.body" >/dev/null || fail "$LAST: $what: $(head -c 600 "$W/$name.body")"
}
ids() { jq -c '[.items[].id]' "$W/$1.body"; }
saved_sb() { [[ -s $W/$1/sb.json ]]; }
listed() { # ID STATE
  v1 listed "/recordings?limit=200"
  [[ $HTTP_STATUS == 200 ]] && jq -e --arg id "$1" --arg s "$2" 'any(.items[]; .id == $id and .state == $s)' \
    "$W/listed.body" >/dev/null
}
played() { # ID FORMAT: how many recording.played entries the audit log holds for ID with FORMAT
  "$SALSA_BIN" audit list --json --limit 0 --state-dir "$STATE" >"$W/audit.json" 2>"$W/audit.err" ||
    fail "salsa audit list failed: $(head -c 400 "$W/audit.err")"
  jq --arg id "$1" --arg f "$2" '[.entries[] | select(.action == "recording.played" and .subject == $id
    and .detail.format == $f)] | length' "$W/audit.json"
}

# --- The server ------------------------------------------------------------------------------------
agent_serve rec57
BASE=$URL

# --- A terminal session and an agent session, closed first -------------------------------------------
# The server anchors at its start and then every 5 s (anchor.rs's ANCHOR_EVERY), and the check waits
# below for SID2 to be anchored. Closed here, before the flood, SID2 is in the tick at 5 s even on
# a loaded machine, and the flood and the list run while that tick comes: closed after them, it
# waited for the tick at 10 s whenever they took over 5 s (the check took 11 s instead of 5.5).
term_run t2 '{"wait_prompt": true}' "$(ty "printf 'REC57-%s\n' OK")" "$(waitfor REC57-OK)"
SID2=$(sid_of t2)
ar_open a1 rec57-a1
ar_act a1-run POST "/sessions/$HANDLE/jobs" '{"cmd": "printf AGENT57", "login": false}'
ar_act a1-close DELETE "/sessions/$HANDLE"

# --- A flooded live session -----------------------------------------------------------------------
term_bg h1 '{"wait_prompt": true}' "$(ty "$FLOOD")" "$(waitfor X-DONE 60000)" '{"sleep_ms": 1000}' \
  '{"scrollback": "sb"}' "$HOLD"
SID1=$SID
until_ok 60 saved_sb h1 || fail "probe h1 saved no scrollback: $(tail -c 600 "$W/h1/probe.err")"
read -r F N B < <(gap_of h1)
[[ $B =~ ^[0-9]+$ ]] || fail "the line below the newest marker is '$B', not a number"
((B == F + N)) || fail "the line below the newest marker holds $B; want first + count = $((F + N))"
got=0
while ((got < N)); do
  c=$((N - got < 1000 ? N - got : 1000))
  v1 "p$got" "/recordings/$SID1/lines?first=$((F + got))&count=$c"
  ok "p$got"
  jq -e --arg id "$SID1" --argjson f "$((F + got))" --argjson c "$c" --argjson s "$((B - N + got))" --argjson k "$LINES" \
    'keys_unsorted == $k and .recording == $id and .first == $f and .count == $c and .complete == true
      and (.lines | length == $c) and ([.lines[] | tonumber] == [range($s; $s + $c)])' "$W/p$got.body" >/dev/null ||
    fail "$LAST: want the numbers $((B - N + got))… ($c, complete): $(head -c 600 "$W/p$got.body")"
  got=$((got + c))
done
echo "ok: the live session's gap [$F, $N] read back through recording_lines, exactly"
for q in "first=-1&count=10:first" "first=x&count=10:first" "first=0&count=0:count" "first=0&count=1001:count" \
  "first=0:count" "count=10:first" "first=0&count=1&bogus=1:bogus" "first=0&first=0&count=1:first"; do
  v1 bad "/recordings/$SID1/lines?${q%:*}"
  problem bad 400 invalid_request "${q##*:}"
done
until_ok 10 listed "$SID1" live || fail "the flooded session isn't listed live: $(head -c 600 "$W/listed.body")"
echo "ok: recording_lines' bad queries are 400 naming the parameter, and the live session is listed live"

until_ok 15 listed "$SID2" complete || fail "$SID2 isn't listed complete: $(head -c 600 "$W/listed.body")"
until_ok 15 listed "$ASID" complete || fail "the agent's $ASID isn't listed complete: $(head -c 600 "$W/listed.body")"

# --- The list -------------------------------------------------------------------------------------------
v1 all "/recordings?limit=200"
ok all
bj all "the list's items, newest first, with the three recordings" --argjson k "$ITEM" --arg a "$SID1" --arg b "$SID2" --arg c "$ASID" \
  'keys == ["items", "next_cursor"] and .next_cursor == null
    and all(.items[]; keys_unsorted == $k and .verification == null and (.id | test("^s-[0-9a-f]{24}$")))
    and ([.items[] | [.started_at, .id]] == ([.items[] | [.started_at, .id]] | sort | reverse))
    and any(.items[]; .id == $a and .kind == "terminal" and .state == "live")
    and any(.items[]; .id == $b and .kind == "terminal" and .state == "complete" and .target == "dev-ssh"
      and .principal == "dev" and .who == "dev" and .duration_ms >= 0 and .bytes > 0)
    and any(.items[]; .id == $c and .kind == "agent" and .state == "complete")'
ALL=$(ids all)
v1 f1 "/recordings?kind=agent&limit=200"
ok f1
bj f1 "kind=agent" --arg c "$ASID" 'any(.items[]; .id == $c) and all(.items[]; .kind == "agent")'
v1 f2 "/recordings?kind=terminal&target=dev-ssh&limit=200"
ok f2
bj f2 "kind=terminal and target=dev-ssh" --arg a "$SID1" --arg b "$SID2" 'any(.items[]; .id == $a) and any(.items[]; .id == $b)
    and all(.items[]; .kind == "terminal" and .target == "dev-ssh")'
v1 f3 "/recordings?q=DEV-SSH&limit=200"
ok f3
bj f3 "q=DEV-SSH (the target, case-insensitive) finds them all" --argjson all "$ALL" '[.items[].id] == $all'
v1 f4 "/recordings?principal=dev&limit=200"
ok f4
bj f4 "principal=dev finds them all" --argjson all "$ALL" '[.items[].id] == $all'
v1 f5 "/recordings?target=nope"
ok f5
bj f5 "target=nope finds none" '.items == [] and .next_cursor == null'
STARTED=$(jq -r --arg b "$SID2" '.items[] | select(.id == $b) | .started_at' "$W/all.body")
v1 f6 "/recordings?since=$STARTED&limit=200"
ok f6
bj f6 "since=$STARTED" --arg b "$SID2" --arg s "$STARTED" 'any(.items[]; .id == $b) and all(.items[]; .started_at >= $s)'
v1 f7 "/recordings?until=$STARTED&limit=200"
ok f7
bj f7 "until=$STARTED" --arg b "$SID2" --arg s "$STARTED" 'all(.items[]; .id != $b and .started_at < $s)'
LATER=$(date -u -d '+1 hour' +%Y-%m-%dT%H:%M:%SZ)
v1 f8 "/recordings?since=$LATER"
ok f8
bj f8 "since an hour from now finds none" '.items == []'
# f7's bound is the first recording's start, so its answer is empty: an `until` that found nothing
# at all would pass it. One an hour from now finds them all.
v1 f9 "/recordings?until=$LATER&limit=200"
ok f9
bj f9 "until an hour from now finds them all" --argjson all "$ALL" '[.items[].id] == $all'
walk=()
cursor=""
FIRST_CURSOR=""
for ((i = 0; i < 400; i++)); do
  v1 w "/recordings?limit=1${cursor:+&cursor=$cursor}"
  ok w
  walk+=("$(jq -r '.items[0].id' "$W/w.body")")
  cursor=$(jq -r '.next_cursor // empty' "$W/w.body")
  [[ -n $cursor ]] || break
  FIRST_CURSOR=${FIRST_CURSOR:-$cursor}
done
[[ $(printf '%s\n' "${walk[@]}" | jq -R . | jq -sc .) == "$ALL" ]] ||
  fail "walking limit=1 by the cursor gave $(printf '%s ' "${walk[@]}"), not $ALL"
for q in "kind=x:kind" "since=x:since" "until=x:until" "since=2026-01-02T00:00:00Z&until=2026-01-01T00:00:00Z:until" \
  "limit=0:limit" "limit=201:limit" "bogus=1:bogus" "kind=agent&kind=agent:kind" "q=:q" \
  "cursor=$FIRST_CURSOR&kind=agent:cursor"; do
  v1 bad "/recordings?${q%:*}"
  problem bad 400 invalid_request "${q##*:}"
done
echo "ok: the list's shape, order, filters and cursor, and its bad parameters' 400s"

# --- A recording, its content, and refusals ------------------------------------------------------------
anchored() {
  v1 g2 "/recordings/$SID2"
  [[ $HTTP_STATUS == 200 ]] && jq -e --argjson v "$VERIF" '.verification | keys_unsorted == $v and .ok == true
      and .error == null and .segments >= 1 and .anchored_segments == .segments and .anchor >= 1' "$W/g2.body" >/dev/null
}
v1 g2 "/recordings/$SID2"
ok g2
bj g2 "recording_get's answer, verified" --argjson k "$ITEM" --argjson v "$VERIF" --arg b "$SID2" 'keys_unsorted == $k and .id == $b
    and (.verification | keys_unsorted == $v and .ok == true and .error == null and .segments >= 1)'
until_ok 15 anchored || fail "$SID2's verification never showed it anchored: $(head -c 600 "$W/g2.body")"
v1 bad "/recordings/$SID2?x=1"
problem bad 400 invalid_request x
for id in "$ZERO" abc; do
  for p in "" /cast /records "/lines?first=0&count=1"; do
    v1 nf "/recordings/$id$p"
    problem nf 404 not_found
  done
done
v1 cast "/recordings/$SID2/cast"
ok cast
[[ $(hdr cast content-type) == application/x-asciicast* ]] || fail "$LAST: Content-Type '$(hdr cast content-type)'"
[[ $(hdr cast content-disposition) == "attachment; filename=\"$SID2.cast\"" ]] ||
  fail "$LAST: Content-Disposition '$(hdr cast content-disposition)'"
head -n 1 "$W/cast.body" | jq -e '.version == 2' >/dev/null || fail "$LAST: the first line is $(head -n 1 "$W/cast.body")"
grep -qF REC57-OK "$W/cast.body" || fail "$LAST: the cast lacks the session's output"
v1 acast "/recordings/$ASID/cast"
ok acast
grep -qF AGENT57 "$W/acast.body" || fail "$LAST: the agent's transcript lacks its job's output"
v1 bad "/recordings/$SID2/cast?x=1"
problem bad 400 invalid_request x
v1 recs "/recordings/$SID2/records"
ok recs
[[ $(hdr recs content-type) == application/vnd.salsa.records* ]] || fail "$LAST: Content-Type '$(hdr recs content-type)'"
python3 -I - "$W/recs.body" "$SID2" <<'PY' || fail "the records' body doesn't start with its summary"
import json, sys
b = open(sys.argv[1], "rb").read()
n = int.from_bytes(b[:4], "big")
s = json.loads(b[4:4 + n])
assert s["format"] == 1 and s["recording"] == sys.argv[2] and s["kind"] == "terminal", s
assert b.endswith(bytes(13)), "no end marker"
PY
for q in "from_ms=-1" "from_ms=x" "from_ms=9007199254740992" "bogus=1"; do
  v1 bad "/recordings/$SID2/records?$q"
  problem bad 400 invalid_request "${q%%=*}"
done
for id in "$SID2" "$ASID"; do
  v1 hl "/recordings/$id/lines?first=0&count=1"
  problem hl 409 history_unavailable
done
echo "ok: a recording's verification, anchored; cast and records; lines refused for ended and agent sessions; 400s and 404s"

# --- Tampering ------------------------------------------------------------------------------------------
R2=$(rfile "$SID2")
cp "$R2" "$W/orig.rec"
rec tamper "$R2" flip-seal 0
v1 gt "/recordings/$SID2"
ok gt
bj gt "a tampered recording's verification" '.verification.ok == false and (.verification.error | test("segment 0")) and .verification.segments == null
    and .verification.anchored_segments == null and .verification.anchor == null'
v1 tc "/recordings/$SID2/cast"
problem tc 409 recording_invalid
v1 tr "/recordings/$SID2/records"
problem tr 409 recording_invalid
cp "$W/orig.rec" "$R2"
v1 gb "/recordings/$SID2"
ok gb
bj gb "the recording put back" '.verification.ok == true'
echo "ok: a tampered recording reads with ok false naming segment 0, and its content is 409 recording_invalid"

# --- The audit, me, and the browser's rules ------------------------------------------------------------
[[ $(played "$SID2" cast) == 1 ]] || fail "$SID2 has $(played "$SID2" cast) recording.played entries for cast, want 1 (one 200, one 409)"
[[ $(played "$SID2" records) == 1 ]] || fail "$SID2 has $(played "$SID2" records) for records, want 1"
[[ $(played "$ASID" cast) == 1 ]] || fail "$ASID has $(played "$ASID" cast) for cast, want 1"
pages=$(((N + 999) / 1000))
[[ $(played "$SID1" lines) == "$pages" ]] || fail "$SID1 has $(played "$SID1" lines) for lines, want $pages"
[[ $(played "$ZERO" cast) == 0 ]] || fail "an unknown recording's refusal was audited"
v1 me /me
ok me
bj me "me for --dev's browser" '.auditor == true and .admin == true'
req GET /api/v1/recordings -H 'Sec-Fetch-Site: cross-site'
[[ $HTTP_STATUS == 403 ]] || fail "a cross-site GET /api/v1/recordings answered $HTTP_STATUS, want 403"
req GET /api/v1/recordings "${SO[@]}" -H 'Origin: https://evil.example'
[[ $HTTP_STATUS == 403 ]] || fail "a foreign Origin's GET /api/v1/recordings answered $HTTP_STATUS, want 403"
echo "ok: each 200 of cast, records and lines audited once, no refusal; me.auditor; the browser's rules"
