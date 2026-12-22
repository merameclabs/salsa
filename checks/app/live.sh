#!/usr/bin/env bash
# The live sessions and the audit log, black-box, in login mode, with a test IdP, no [admin] roles
# and no [recording] table (so admins hold `admin` and auditors `auditor`), and
# [admin] step_up = false (step-up off: the IdP's sign-in isn't a passkey, and seeing someone else's
# screen needs one; step-up is the Rust tests' and app-step-up-seen.spec.ts's).
# - alice (ops) holds a terminal session on dev-ssh; carol holds auditor and dave admin; bob (ops)
#   is neither.
# - The list follows it: listed to dave and carol once it opens, with who, where and since when,
#   and alice its controller; gone once it ends. bob and alice are 403 at both lists.
# - Its thumbnail: dave and carol read its screen as text (text/plain, Salsa-Age-Ms 0, no-store),
#   and no read is audited; alice and bob are 403, for an unknown id too; to carol an unknown id is
#   404, and a query 400.
# - dave watches it through a launch's join, and his viewer is in its participants; the join is
#   audited as session.watched by dave.
# - carol can't end it (403, nothing written); dave ends it: 204, alice's connection gets Closed
#   ended_by_admin, a second end is 404, and the audit log has session.ended by dave then
#   session.closed with ended_by_admin.
# - The audit log, as carol: found by what (an action, a family), who (alice's email, her id) and
#   when (today, and a day before), newest first; exported as JSON Lines, oldest first, the same
#   entries, and audited as audit.exported.
# - Without a sign-in, 401.
set -euo pipefail
source "$REPO_ROOT/checks/16-terminal-recording-and-playback/lib.sh"
trap cleanup16 EXIT
SO=(-H 'Sec-Fetch-Site: same-origin')

as() { # WHO METHOD PATH [CURL ARGS...]: the operation at /api/v1PATH with WHO's sign-in
  local who=$1 m=$2 p=$3
  shift 3
  req "$m" "/api/v1$p" -b "$W/$who.jar" "${SO[@]}" "$@"
}
okj() { # JQ FILTER WHAT: a 200 whose body holds
  [[ $HTTP_STATUS == 200 ]] || fail "$LAST answered $HTTP_STATUS: $(head -c 400 "$RESP")"
  jq -e "$1" "$RESP" >/dev/null || fail "$LAST: $2: $(head -c 800 "$RESP")"
}
problem() { # STATUS CODE
  [[ $HTTP_STATUS == "$1" ]] || fail "$LAST answered $HTTP_STATUS, want $1: $(head -c 400 "$RESP")"
  jq -e --arg c "$2" --argjson s "$1" '.status == $s and .code == $c' "$RESP" >/dev/null ||
    fail "$LAST: not a $1 $2 problem: $(head -c 400 "$RESP")"
}
listed() { # WHO: the live list holds alice's session
  as "$1" GET "/live-sessions?limit=200"
  [[ $HTTP_STATUS == 200 ]] && jq -e --arg id "$SID" 'any(.items[]; .id == $id)' "$RESP" >/dev/null
}
gone() { # the live list (dave's) doesn't hold it
  as dave GET "/live-sessions?limit=200"
  [[ $HTTP_STATUS == 200 ]] && jq -e --arg id "$SID" 'all(.items[]; .id != $id)' "$RESP" >/dev/null
}
audit_has_export() { # carol exported SID's entries
  tcli audit-export audit list --json --limit 0
  jq -e --arg s "$SID" --arg c "$CAROL" 'any(.entries[]; .action == "audit.exported" and .actor == $c
      and .detail.subject == $s and .detail.entries >= 4)' "$W/audit-export.out" >/dev/null
}
entries_now() { tcli "audit-$1" audit list --json --limit 0 && cat "$W/audit-$1.out"; }
audit_has() { # ACTION: the audit log has ACTION about SID
  tcli audit-has audit list --json --limit 0
  jq -e --arg a "$1" --arg s "$SID" 'any(.entries[]; .action == $a and .subject == $s)' "$W/audit-has.out" >/dev/null
}

# --- Login mode, four people --------------------------------------------------------------------------------
sshd_start
PORT=$(held_port)
PUBLIC=https://localhost:$PORT
BASE=""
STATE=$W/login
idp_start
login_config "$W/login.toml" "$(printf '[admin]\nstep_up = false')"
add_target dev-ssh ops
for g in "alice ops" "bob ops" "carol auditor" "dave admin"; do
  read -r who role <<<"$g"
  tcli "grant-$who" user grant "$who@example.test" "$role"
  want_rc "grant-$who" 0
done
login_start "$W/login.toml"
for who in alice bob carol dave; do sign_in "$W/$who.jar" "$who@example.test"; done
as alice GET /me
ALICE=$(jq -r .id "$RESP")
as dave GET /me
DAVE=$(jq -r .id "$RESP")
as carol GET /me
CAROL=$(jq -r .id "$RESP")
[[ $ALICE == u-* && $DAVE == u-* && $CAROL == u-* ]] || fail "me didn't name alice, dave and carol"

# alice's session, held until the server closes it.
_steps "$W/alice" '{"wait_prompt": true}' '{"wait_closed": true, "timeout_ms": 120000}'
probe "$W/alice.jar" --target dev-ssh --script "$W/alice/script.jsonl" --out "$W/alice" \
  >"$W/alice/probe.out" 2>"$W/alice/probe.err" </dev/null &
PROBE=$!
BGS+=("$PROBE")
SID=""
for ((i = 0; i < 1500; i++)); do # up to 15 s
  SID=$(jq -er .session_id "$W/alice/session.json" 2>/dev/null) && break
  SID=""
  alive "$PROBE" || fail "alice's probe exited before it opened: $(tail -c 800 "$W/alice/probe.err")"
  sleep 0.01
done
[[ $SID == s-* ]] || fail "alice's session didn't open within 15 s: $(tail -c 800 "$W/alice/probe.err")"

# --- The list follows it ------------------------------------------------------------------------------------
for who in dave carol; do
  until_ok 10 listed "$who" || fail "$who's live list doesn't hold alice's session $SID: $(head -c 600 "$RESP")"
  jq -e --arg id "$SID" --arg a "$ALICE" '.items[] | select(.id == $id)
      | .who == "alice@example.test" and .principal == $a and .target == "dev-ssh" and .kind == "terminal"
        and .handle == null and .watch == $id and (.started_at | test("^[0-9-]{10}T[0-9:]{8}Z$"))
        and ([.participants[] | .role] == ["controller"])' "$RESP" >/dev/null ||
    fail "$who's row for $SID: $(jq -c --arg id "$SID" '.items[] | select(.id == $id)' "$RESP")"
done
for who in alice bob; do
  for p in /live-sessions /audit /audit/export; do
    as "$who" GET "$p"
    problem 403 forbidden
  done
done
echo "ok: the live list holds alice's session for an admin and an auditor, and refuses the others"

# --- Its thumbnail ------------------------------------------------------------------------------------------
entries_now before-thumb >"$W/before-thumb.json"
for who in dave carol; do
  as "$who" GET "/live-sessions/$SID/thumbnail"
  [[ $HTTP_STATUS == 200 ]] || fail "$who's read of $SID's thumbnail answered $HTTP_STATUS: $(head -c 300 "$RESP")"
  [[ $(header content-type) == 'text/plain; charset=utf-8' ]] || fail "$who's thumbnail's Content-Type is '$(header content-type)'"
  [[ $(header salsa-age-ms) == 0 ]] || fail "$who's terminal thumbnail's Salsa-Age-Ms is '$(header salsa-age-ms)', want 0"
  [[ $(header cache-control) == no-store ]] || fail "$who's thumbnail's Cache-Control is '$(header cache-control)'"
  grep -q '[^[:space:]]' "$RESP" || fail "$who's thumbnail of $SID holds no text: $(head -c 300 "$RESP" | od -c | head -5)"
done
entries_now after-thumb >"$W/after-thumb.json"
cmp -s "$W/before-thumb.json" "$W/after-thumb.json" ||
  fail "a thumbnail's read wrote to the audit log: $(diff "$W/before-thumb.json" "$W/after-thumb.json" | head)"
for who in alice bob; do
  for id in "$SID" s-0000000000000000000000ff; do
    as "$who" GET "/live-sessions/$id/thumbnail"
    problem 403 forbidden
  done
done
as carol GET /live-sessions/s-0000000000000000000000ff/thumbnail
problem 404 not_found
as carol GET "/live-sessions/$SID/thumbnail?x=1"
problem 400 invalid_request
echo "ok: an admin and an auditor read its thumbnail, its screen's text, unaudited; the others are refused"

# --- dave watches it ----------------------------------------------------------------------------------------
as dave POST /launches -H 'Content-Type: application/json' --data-binary "{\"join\":\"$SID\"}"
okj '.code | type == "string"' "dave's launch of a join"
as bob POST /launches -H 'Content-Type: application/json' --data-binary "{\"join\":\"$SID\"}"
problem 404 not_found
# The watch itself, over SWP: dave joins as a viewer; bob can't.
probe "$W/dave.jar" --join "$SID" >"$W/dave-join.out" 2>"$W/dave-join.err" </dev/null ||
  fail "dave's join of $SID failed: $(tail -c 600 "$W/dave-join.err")"
probe "$W/bob.jar" --join "$SID" --expect-error unknown_session >"$W/bob-join.out" 2>"$W/bob-join.err" </dev/null ||
  fail "bob's join of $SID wasn't refused with unknown_session: $(tail -c 600 "$W/bob-join.err")"
until_ok 10 audit_has session.watched || fail "no session.watched entry for $SID"
jq -e --arg s "$SID" --arg d "$DAVE" --arg a "$ALICE" '[.entries[] | select(.action == "session.watched" and .subject == $s)]
    | length == 1 and .[0].actor == $d and .[0].detail == {"owner": $a, "target": "dev-ssh"}' "$W/audit-has.out" >/dev/null ||
  fail "session.watched for $SID isn't one entry by dave: $(jq -c '.entries[-5:]' "$W/audit-has.out")"
echo "ok: an admin watches another's session through a join, audited as session.watched; another person can't"

# --- carol can't end it; dave does --------------------------------------------------------------------------
entries_now before >"$W/before.json"
as carol POST "/admin/live-sessions/$SID/end"
problem 403 forbidden
as alice POST "/admin/live-sessions/$SID/end"
problem 403 forbidden
entries_now after >"$W/after.json"
cmp -s "$W/before.json" "$W/after.json" || fail "a refused end wrote to the audit log: $(diff "$W/before.json" "$W/after.json" | head)"
alive "$PROBE" || fail "alice's probe ended before dave ended her session: $(tail -c 600 "$W/alice/probe.err")"
as dave POST "/admin/live-sessions/$SID/end"
[[ $HTTP_STATUS == 204 ]] || fail "dave's end of $SID answered $HTTP_STATUS: $(head -c 300 "$RESP")"
wait_gone 15 "$PROBE" || fail "alice's probe didn't end within 15 s of dave's end"
jq -e 'select(.type == "Closed") | .reason == "ended_by_admin"' "$W/alice/events.jsonl" >/dev/null ||
  fail "alice's connection didn't get Closed ended_by_admin: $(grep Closed "$W/alice/events.jsonl" | head -c 300)"
until_ok 10 gone || fail "the live list still holds $SID after its end"
as dave POST "/admin/live-sessions/$SID/end"
problem 404 not_found
until_ok 10 audit_has session.closed || fail "no session.closed entry for $SID"
jq -e --arg s "$SID" --arg d "$DAVE" --arg a "$ALICE" '[.entries[] | select(.subject == $s) | .action] as $acts
    | ($acts | index("session.ended")) < ($acts | index("session.closed"))
    and any(.entries[]; .subject == $s and .action == "session.ended" and .actor == $d
          and .detail == {"owner": $a, "target": "dev-ssh"})
    and any(.entries[]; .subject == $s and .action == "session.closed" and .detail.reason == "ended_by_admin")'   "$W/audit-has.out" >/dev/null ||
  fail "the audit log for $SID: $(jq -c --arg s "$SID" '[.entries[] | select(.subject == $s)]' "$W/audit-has.out")"
echo "ok: an auditor and a person can't end it; an admin does, its person gets Closed ended_by_admin, audited"

# --- The audit log, as carol ---------------------------------------------------------------------------------
TODAY=$(date -u +%Y-%m-%dT00:00:00Z)
as carol GET "/audit?subject=$SID&limit=200"
okj '[.items[].seq] as $s | $s == ($s | sort | reverse) and ($s | length) >= 4' "newest first, every entry of $SID"
okj '[.items[].action] | index("session.ended") != null' "session.ended among $SID's entries"
as carol GET "/audit?subject=$SID&action=session.ended"
okj "[.items[] | .actor] == [\"$DAVE\"] and .items[0].who == \"dave@example.test\"" "what: session.ended, by dave"
as carol GET "/audit?subject=$SID&action=session."
okj '[.items[].action] == ["session.closed", "session.ended", "session.watched", "session.opened"]' "what: the session family, newest first"
for who in alice@example.test ALICE@EXAMPLE.TEST "$ALICE"; do
  as carol GET "/audit?subject=$SID&actor=$who"
  okj '[.items[].action] as $a | ($a | index("session.opened")) != null and all(.items[]; .who == "alice@example.test")' "who: $who"
done
as carol GET "/audit?subject=$SID&since=$TODAY"
okj '(.items | length) >= 4' "when: today"
as carol GET "/audit?subject=$SID&until=$TODAY"
okj '.items == []' "when: before today"
as carol GET "/audit?since=yesterday"
problem 400 invalid_request
as carol GET "/audit/export?subject=$SID"
[[ $HTTP_STATUS == 200 ]] || fail "the export answered $HTTP_STATUS: $(head -c 300 "$RESP")"
[[ $(header content-type) == application/jsonl ]] || fail "the export's Content-Type is '$(header content-type)'"
[[ $(header content-disposition) == 'attachment; filename="audit.jsonl"' ]] ||
  fail "the export's Content-Disposition is '$(header content-disposition)'"
jq -cs '[.[].seq]' "$RESP" >"$W/export-seqs.json" || fail "the export isn't JSON Lines: $(head -c 300 "$RESP")"
as carol GET "/audit?subject=$SID&limit=200"
jq -c '[.items[].seq] | reverse' "$RESP" >"$W/list-seqs.json"
cmp -s "$W/export-seqs.json" "$W/list-seqs.json" ||
  fail "the export's entries $(cat "$W/export-seqs.json") aren't the list's, oldest first: $(cat "$W/list-seqs.json")"
until_ok 10 audit_has_export || fail "no audit.exported entry by carol"
echo "ok: the audit log found by what, who and when, newest first, and exported as JSON Lines, audited"

req GET /api/v1/live-sessions "${SO[@]}"
[[ $HTTP_STATUS == 401 ]] || fail "GET /api/v1/live-sessions without a sign-in answered $HTTP_STATUS, want 401"
req GET /api/v1/audit "${SO[@]}"
[[ $HTTP_STATUS == 401 ]] || fail "GET /api/v1/audit without a sign-in answered $HTTP_STATUS, want 401"
echo "ok: no sign-in is 401"
