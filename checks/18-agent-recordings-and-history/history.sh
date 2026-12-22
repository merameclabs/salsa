#!/usr/bin/env bash
# Gate 18: the history view's endpoint, black-box: the contract's `recording_lines`. A probe floods
# `seq 1 300000` on dev-ssh (the flood makes gaps), saves its client's scrollback, and holds the
# session open. Line L of the flood holds the number L, and the line below a marker is line first +
# count.
# - --dev:
#   - for the newest gap whose marker the probe's scrollback holds, the endpoint's pages give
#     exactly the N numbers before the line below the marker, consecutive, complete;
#   - a page past the recording's end is 200 with fewer lines and complete false;
#   - 400 invalid_request for a bad first or count; 404 not_found for an unknown id;
#   - 409 history_unavailable for an agent recording, and for a session that has ended;
#   - the audit entry recording.played with {"format": "lines"}, and the `recording played` line.
# - Login mode, [recording] auditor_role = "audit": alice's live session, flooded the same way;
#   alice and carol (the auditor) get its lines, bob gets 403 forbidden, a cross-site request 403,
#   and a request without a session 401.
set -euo pipefail
source "$REPO_ROOT/checks/18-agent-recordings-and-history/lib.sh"
trap cleanup18 EXIT

FLOOD="seq 1 300000; printf 'X-%s\n' DONE"
HOLD='{"sleep_ms": 120000}'
ZERO="s-000000000000000000000000"
KEYS='["recording", "first", "count", "lines", "complete"]'

# page NAME ID FIRST COUNT START [CURL ARGS...]: one page of lines, which must be the numbers START,
# START + 1, …: COUNT of them, complete.
page() {
  local name=$1 id=$2 first=$3 count=$4 start=$5
  shift 5
  lines "$name" "$id" "first=$first&count=$count" "$@"
  [[ $HTTP_STATUS == 200 ]] || fail "$LAST answered $HTTP_STATUS: $(head -c 400 "$W/$name.lines.json")"
  jq -e --arg id "$id" --argjson f "$first" --argjson c "$count" --argjson s "$start" --argjson k "$KEYS" \
    'keys_unsorted == $k and .recording == $id and .first == $f and .count == $c and .complete == true
      and (.lines | length == $c) and ([.lines[] | tonumber] == [range($s; $s + $c)])' \
    "$W/$name.lines.json" >/dev/null ||
    fail "$LAST: want the numbers $start… ($count, complete): $(head -c 600 "$W/$name.lines.json")"
}
# refused NAME STATUS CODE [PATTERN]: the last `lines NAME` answered STATUS with the contract's
# problem details.
refused() {
  [[ $HTTP_STATUS == "$2" ]] || fail "$LAST answered $HTTP_STATUS, want $2: $(head -c 400 "$W/$1.lines.json")"
  jq -e --arg c "$3" --arg p "${4:-}" --argjson s "$2" '.code == $c and .status == $s and .retryable == false
      and (.detail | type == "string" and length > 0 and test($p))' "$W/$1.lines.json" >/dev/null ||
    fail "$LAST: want the problem details with $3 ${4:+matching $4}: $(head -c 400 "$W/$1.lines.json")"
}
saved_sb() { [[ -s $W/$1/sb.json ]]; }

# --- --dev --------------------------------------------------------------------------------------
rec_serve hist
BASE=$URL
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
  page "p$got" "$SID1" "$((F + got))" "$c" "$((B - N + got))"
  got=$((got + c))
done
echo "ok: the gap [$F, $N] read back in $(((N + 999) / 1000)) pages, exactly"
lines past "$SID1" "first=100000000&count=10"
[[ $HTTP_STATUS == 200 ]] && jq -e --argjson k "$KEYS" 'keys_unsorted == $k and .complete == false and (.lines | length == 0)' \
  "$W/past.lines.json" >/dev/null || fail "$LAST answered $HTTP_STATUS: $(head -c 400 "$W/past.lines.json")"
for q in "first=-1&count=10" "first=x&count=10" "first=0&count=0" "first=0&count=1001" "first=0" "count=10" \
  "first=9007199254740992&count=1"; do
  lines bad "$SID1" "$q"
  refused bad 400 invalid_request
done
for id in "$ZERO" abc; do
  lines unknown "$id" "first=0&count=10"
  refused unknown 404 not_found
done
ar_open agent phase18-hist
lines agent "$ASID" "first=0&count=10"
refused agent 409 history_unavailable "agent session"
term_run h2 '{"wait_prompt": true}' "$(ty "seq 1 50; printf 'Y-%s\n' DONE")" "$(waitfor Y-DONE)" "$(ty exit)" \
  '{"wait_closed": true}'
SID2=$(sid_of h2)
lines ended "$SID2" "first=0&count=10"
refused ended 409 history_unavailable "has ended"
log_has 'history unavailable' "recording=\"?$SID2\"?( |\$)" || fail "no 'history unavailable' line for $SID2"
played() { audit_has recording.played "$SID1" '{"format": "lines"}'; }
until_ok 5 played || fail "no recording.played entry with {\"format\": \"lines\"} for $SID1: $(tail -c 600 "$W/audit.out")"
log_has 'recording played' "recording=\"?$SID1\"?( |\$)" 'format="?lines"?( |$)' ||
  fail "no 'recording played' line with format lines for $SID1"
kill -TERM "$BG_PID" 2>/dev/null || true
salsa_stop || fail "salsa serve didn't stop cleanly"

# --- login mode ---------------------------------------------------------------------------------
PORT=$(held_port)
PUBLIC=https://localhost:$PORT
BASE=""
STATE=$W/login
idp_start
# [admin] step_up = false (step-up off: the IdP's sign-in isn't a passkey, and seeing someone else's screen needs one; step-up is the Rust tests' and app-step-up-seen.spec.ts's).
login_config "$W/login.toml" "$(printf '[recording]\nauditor_role = "audit"\n\n[admin]\nstep_up = false')"
add_target dev-ssh ops
add_target lab-ssh lab
for g in "alice ops" "bob lab" "carol audit"; do
  read -r who role <<<"$g"
  tcli "grant-$who" user grant "$who@example.test" "$role"
  want_rc "grant-$who" 0
done
login_start "$W/login.toml"
for who in alice bob carol; do sign_in "$W/$who.jar" "$who@example.test"; done
_steps "$W/la" '{"wait_prompt": true}' "$(ty "$FLOOD")" "$(waitfor X-DONE 60000)" '{"sleep_ms": 1000}' \
  '{"scrollback": "sb"}' "$HOLD"
probe "$W/alice.jar" --target dev-ssh --size 80x24 --script "$W/la/script.jsonl" --out "$W/la" \
  >"$W/la/probe.out" 2>"$W/la/probe.err" </dev/null &
BGS+=("$!")
until_ok 60 saved_sb la || fail "alice's probe saved no scrollback: $(tail -c 600 "$W/la/probe.err")"
SA=$(sid_of la)
read -r F N B < <(gap_of la)
((B == F + N)) || fail "alice's flood: the line below the newest marker holds $B; want $((F + N))"
c=$((N < 10 ? N : 10))
SO=(-H 'Sec-Fetch-Site: same-origin')
page alice "$SA" "$F" "$c" "$((B - N))" -b "$W/alice.jar" "${SO[@]}"
page carol "$SA" "$F" "$c" "$((B - N))" -b "$W/carol.jar" "${SO[@]}"
lines bob "$SA" "first=$F&count=$c" -b "$W/bob.jar" "${SO[@]}"
refused bob 403 forbidden
lines cross "$SA" "first=$F&count=$c" -b "$W/alice.jar" -H 'Sec-Fetch-Site: cross-site'
[[ $HTTP_STATUS == 403 ]] || fail "a cross-site request for alice's lines answered $HTTP_STATUS, want 403"
lines anon "$SA" "first=$F&count=$c" "${SO[@]}"
[[ $HTTP_STATUS == 401 ]] || fail "a request without a session answered $HTTP_STATUS, want 401"
echo "ok: the lines endpoint gives exactly the lines a gap skipped, to the session's owner and auditors only"
