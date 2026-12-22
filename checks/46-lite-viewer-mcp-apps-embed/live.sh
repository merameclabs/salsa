#!/usr/bin/env bash
# Gate 46: /swp/live and live-view slots, black-box, in --dev, on the fake desktop (its input log
# shows what reaches the target).
# - `probe watch --live` (a view ticket from live_view_ticket, as --dev's agent) with Origin
#   https://evil.example, and again with Origin null: Joined as viewer, a still, then video; the
#   person's watcher lists it as `dev (live view)`.
# - A view ticket at /swp, and a launch's join ticket at /swp/live: each refused, ticket_refused
#   and close 4003, logged with reason endpoint.
# - The live slot's pointer and key events reach nothing, and it gets not_controller; take_over
#   naming its viewer is 409, "… is a live view …".
# - egress rects on /swp/live is egress_unsupported.
set -euo pipefail
source "$REPO_ROOT/checks/46-lite-viewer-mcp-apps-embed/lib.sh"
trap cleanup45 EXIT

fake_start F
watch_env "$(fake_toml fake "$F_PORT")"
call o1 session_open '{"target":"fake","open_key":"live-1"}'
H=$(jq -er .sc.handle "$W/o1.json")
LIVE_URL=${SALSA_SWP%/swp}/swp/live

# --- 1. Any Origin, a still, then video; the name in Watchers ------------------------------------
steps "$W/p.script" '{"wait_key": 1, "timeout_ms": 15000}' "{\"wait_file\": \"$W/p.cue\", \"timeout_ms\": 90000}" '{"close": true}'
pw_bg P "$H" "$W/p.script"
viewer_of P >/dev/null
steps "$W/l.script" '{"wait_key": 1, "timeout_ms": 15000}' '{"wait_watchers": 2, "timeout_ms": 10000}' '{"close": true}'
for o in "https://evil.example" null; do
  name=L${o//[^a-z]/}
  live "$name" "$H" "$W/l.script" --origin "$o"
  [[ $RC == 0 ]] || fail "the live view with Origin $o ended with $RC: $(reason_of "$name")"
  jq -e '.role == "viewer"' "$W/$name/session.json" >/dev/null || fail "Origin $o: the live view joined as $(cat "$W/$name/session.json")"
  jq -e --arg u "$LIVE_URL" '.url == $u and .kind == "vnc" and (has("ticket") | not)' "$W/$name/ticket.json" >/dev/null ||
    fail "Origin $o: ticket.json $(cat "$W/$name/ticket.json")"
  ev "$name" '(map(.type) | index("Still")) as $s | (map(.type) | index("VideoConfig")) as $c
    | $s != null and $c != null and $s < $c and any(.[]; .type == "VideoFrame" and .key)' ||
    fail "Origin $o: no still, then config and key frame: $(evs "$name")"
done
wait_for 10 ev P 'any(.[]; .type == "Watchers" and (.names | index("dev (live view)")) != null and .count == 2)' ||
  fail "the person's watcher never listed 'dev (live view)': $(evs P)"
echo "ok: /swp/live takes Origin https://evil.example and null; a viewer, a still, then video; listed as 'dev (live view)'"

# --- 2. Each endpoint takes only its own tickets ---------------------------------------------------
steps "$W/x.script" '{"wait_key": 1, "timeout_ms": 5000}' '{"close": true}'
live LS "$H" "$W/x.script" --live-url "$SALSA_SWP"
[[ $RC != 0 ]] || fail "a view ticket at /swp attached: $(reason_of LS)"
grep -q 'ticket_refused' "$W/LS.err" "$W/LS/events.jsonl" 2>/dev/null || fail "a view ticket at /swp: no ticket_refused: $(reason_of LS)"
RC=0
"$DEV" probe watch --url "$LIVE_URL" --insecure --join "$H" --script "$W/x.script" --out "$W/JL" >"$W/JL.out" 2>"$W/JL.err" || RC=$?
[[ $RC != 0 ]] || fail "a launch's join ticket at /swp/live attached: $(reason_of JL)"
grep -q 'ticket_refused' "$W/JL.err" "$W/JL/events.jsonl" 2>/dev/null || fail "a join ticket at /swp/live: no ticket_refused: $(reason_of JL)"
wait_for 5 log_has 'ticket refused' 'endpoint' || fail "salsa serve logged no 'ticket refused' with reason endpoint"
echo "ok: /swp refuses a view ticket, and /swp/live a join ticket: ticket_refused, logged with reason endpoint"

# --- 3. A live view is view-only ----------------------------------------------------------------
N=$(($(lines "$F_EVENTS") + 1))
steps "$W/in.script" '{"wait_key": 1, "timeout_ms": 15000}' '{"pointer": {"x": 40, "y": 40, "buttons": 1}}' \
  '{"pointer": {"x": 40, "y": 40, "buttons": 0}}' '{"keysym": {"keysym": 97, "down": true}}' \
  '{"keysym": {"keysym": 97, "down": false}}' "{\"wait_file\": \"$W/in.cue\", \"timeout_ms\": 30000}" '{"close": true}'
live_bg LI "$H" "$W/in.script"
LI_VIEWER=$(viewer_of LI)
wait_for 10 ev LI 'any(.[]; .type == "Error" and .code == "not_controller")' || fail "the live view's input got no not_controller: $(evs LI)"
lease t1 "$H" take_over "$LI_VIEWER"
[[ $HTTP_STATUS == 409 ]] || fail "take_over of the live view: HTTP $HTTP_STATUS, want 409: $(cat "$W/t1.json")"
jq -e --arg v "$LI_VIEWER" '.code == "precondition_failed" and (.detail | contains("viewer " + $v + " is a live view"))' \
  "$W/t1.json" >/dev/null || fail "take_over of the live view: $(cat "$W/t1.json")"
sleep 1 # the fake logs what reaches it at once; a second is ample for the last key's path
fake_since "$F_EVENTS" "$N" >"$W/in.events"
jq -e 'length == 0' "$W/in.events" >/dev/null || fail "the live view's input reached the target: $(head -c 600 "$W/in.events")"
cue in
pw_done LI 15 || fail "the live view ended with $RC: $(reason_of LI)"
echo "ok: a live view's pointer and keys reach nothing (not_controller), and take_over of it is 409"

# --- 4. Egress ----------------------------------------------------------------------------------
live LR "$H" "$W/x.script" --egress rects
[[ $RC != 0 ]] || fail "a live view with egress rects attached: $(reason_of LR)"
grep -q 'egress_unsupported' "$W/LR.err" "$W/LR/events.jsonl" 2>/dev/null || fail "egress rects: no egress_unsupported: $(reason_of LR)"
echo "ok: a live view's egress rects is egress_unsupported"

cue p
pw_done P 15 || fail "the person's watcher ended with $RC: $(reason_of P)"
call c1 session_close "$(jq -nc --arg h "$H" '{handle: $h}')"
