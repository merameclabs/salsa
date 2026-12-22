#!/usr/bin/env bash
# Gate 45: the frame budget, black-box, in --dev, with [budget] desktops = 2 and
# encode_units = 10, on three 1024x768 vnc testenvs (a native or full watch rung costs 4 units,
# a half_rate one 2).
# - Two openers hold both places: a third Open is at_capacity; an agent's MCP and REST opens are
#   rate_limited (429, Retry-After 5); nothing more is spawned. /api/dev/budget: 2 of 2, 8 of 10.
# - A watcher of session 1: its watch rung starts at half_rate (10 of 10), at most 15 frames a second.
# - A watcher of session 2: session 2's watch rung goes off, and its watcher gets stills (budget).
# - Session 1's watcher leaves: session 2's rung rises to half_rate within 4 s, and its watcher
#   gets a VideoConfig and a key frame.
# - Session 1 ends: its place frees, and a new Open works.
set -euo pipefail
source "$REPO_ROOT/checks/45-v-watch-rungs-watchers-stills/lib.sh"
trap cleanup45 EXIT

vnc_start A
vnc_start B
vnc_start C
v_env "$(
  budget_toml 2 10
  video_toml dev-a "$A_PORT"
  video_toml dev-b "$B_PORT"
  video_toml dev-c "$C_PORT"
)"
video_on A
video_on B
opener O1 dev-a 40000
opener O2 dev-b 90000

# --- 1. Desktops: both places taken ---------------------------------------------------------------
before=$(adapters)
desktop X dev-c --egress v --expect-error at_capacity
[[ $RC == 0 ]] || fail "a third Open: $(cat "$W/X.json" "$W/X.err" | head -c 600)"
log_has 'desktop refused: at capacity' 'used="?2' 'max="?2' || fail "no 'desktop refused: at capacity' line with used 2 and max 2"
call ag1 session_open '{"target":"dev-c","open_key":"budget-1"}'
jq_at "$W/ag1.json" '.is_error == true and .sc.code == "rate_limited" and .sc.retryable == true
    and (.sc.message | test("\\[budget\\] desktops = 2") and endswith("retry after 5 s"))' ||
  fail "an agent's MCP session_open over the budget: $(head -c 600 "$W/ag1.json")"
auth_headers POST "$API/sessions" "$W/rest.h"
code=$(curl -sS -k -D "$W/rest.headers" -o "$W/rest.json" -w '%{http_code}' -H @"$W/rest.h" \
  -H 'Content-Type: application/json' --data-binary '{"target":"dev-c","open_key":"budget-2"}' "$API/sessions") ||
  fail "curl POST /sessions failed"
[[ $code == 429 ]] || fail "an agent's REST session_open over the budget: HTTP $code: $(head -c 400 "$W/rest.json")"
jq_at "$W/rest.json" '.error.code == "rate_limited" and .error.retryable == true' || fail "the REST refusal's body: $(cat "$W/rest.json")"
grep -qi '^retry-after: 5' "$W/rest.headers" || fail "the REST refusal has no Retry-After: 5: $(cat "$W/rest.headers")"
sleep 0.5
[[ $(adapters) == "$before" ]] || fail "a refused open started an adapter ($before -> $(adapters))"
budget_at b1
jq_at "$W/b1.json" '.desktops == {"used": 2, "max": 2} and .encode_units == {"used": 8, "max": 10}
    and ([.rungs[] | select(.rung == "native" and .level == "full" and .units == 4 and .picture == [1024, 768])] | length) == 2
    and ([.rungs[] | select(.rung == "watch")] | length) == 0' ||
  fail "the budget with two openers: $(cat "$W/b1.json")"
echo "ok: two desktops take both places; a person's third open is at_capacity, an agent's rate_limited"

# --- 2. A watcher of session 1: half_rate ---------------------------------------------------------
steps "$W/w1.script" '{"wait_key": 1, "timeout_ms": 10000}' "{\"wait_file\": \"$W/w1.cue\", \"timeout_ms\": 60000}" '{"close": true}'
watcher W1 "$O1_SID" "$W/w1.script"
wait_for 10 ev W1 'any(.[]; .type == "VideoFrame" and .key)' || fail "W1 got no key frame: $(evs W1)"
budget_at b2
jq -e --arg s "$O1_SID" '.encode_units == {"used": 10, "max": 10}
    and ([.rungs[] | select(.session == $s and .rung == "watch")][0] | .level == "half_rate" and .units == 2)' "$W/b2.json" >/dev/null ||
  fail "session 1's watch rung with the budget full: $(cat "$W/b2.json")"
sleep 4
ev W1 '[.[] | select(.type == "VideoFrame")] as $f | ($f[-1].t_ms - $f[0].t_ms) as $span
  | $span >= 3000 and (($f | length) - 1) <= ($span / 1000 * 15 + 2)' ||
  fail "W1's frames came faster than 15 a second: $(frames_of W1 | jq -c 'map([.frame, .t_ms])' | head -c 1200)"
echo "ok: a watcher of session 1 gets its watch rung at half_rate, at most 15 frames a second"

# --- 3. A watcher of session 2: off, and stills --------------------------------------------------------
steps "$W/w2.script" '{"wait_still": 3, "timeout_ms": 15000}' '{"wait_key": 1, "timeout_ms": 20000}' \
  "{\"wait_file\": \"$W/w2.cue\", \"timeout_ms\": 60000}" '{"close": true}'
watcher W2 "$O2_SID" "$W/w2.script"
wait_for 15 ev W2 '[.[] | select(.type == "Still" and .reason == "budget")] | length >= 2' ||
  fail "W2 got no budget stills: $(evs W2)"
budget_at b3
jq -e --arg s1 "$O1_SID" --arg s2 "$O2_SID" '.encode_units.used == 10
    and ([.rungs[] | select(.session == $s2 and .rung == "watch")][0] | .level == "off" and .units == 0)
    and ([.rungs[] | select(.session == $s1 and .rung == "watch")][0] | .level == "half_rate")' "$W/b3.json" >/dev/null ||
  fail "the budget with both watchers: $(cat "$W/b3.json")"
log_has 'watch rung level' "session=\"?$(regex_quote "$O2_SID")" 'level="?off' || fail "no 'watch rung level' line for session 2's off"
ev W2 '[.[] | select(.type == "VideoFrame")] | length == 0' || fail "W2 got video while its rung was off: $(evs W2)"
echo "ok: session 2's watch rung is off, and its watcher gets stills (budget)"

# --- 4. Session 1's watcher leaves: session 2's rung rises --------------------------------------------
cue w1
pw_done W1 15 || fail "W1 ended with $RC: $(tail -c 600 "$W/W1.err")"
risen() {
  budget_at b4 && jq -e --arg s "$O2_SID" '[.rungs[] | select(.session == $s and .rung == "watch")][0] | .level == "half_rate"' "$W/b4.json" >/dev/null
}
wait_for 4 risen || fail "session 2's watch rung didn't rise to half_rate within 4 s: $(cat "$W/b4.json")"
wait_for 6 ev W2 'any(.[]; .type == "VideoFrame" and .key)' || fail "W2 got no key frame once its rung started: $(evs W2)"
ev W2 '([.[] | select(.type == "Still")] | last | .t_ms) as $s | ([.[] | select(.type == "VideoConfig")][0].t_ms) as $c
  | ([.[] | select(.type == "VideoFrame" and .key)][0].t_ms) as $k | $s <= $c and $c <= $k' ||
  fail "W2: its last still, then a VideoConfig, then a key frame: $(evs W2)"
echo "ok: once session 1's watcher left, session 2's rung rose and its watcher got video"

# --- 5. A freed place ---------------------------------------------------------------------------------
probe_done O1 60 || fail "session 1's opener didn't end"
freed() { budget_at b5 && jq_at "$W/b5.json" '.desktops.used == 1'; }
wait_for 10 freed || fail "session 1's place wasn't freed: $(cat "$W/b5.json")"
desktop Y dev-c --egress v --hold-ms 500
[[ $RC == 0 ]] || fail "an open once a place was free: $(jq -c '{error, closed}' "$W/Y.json" 2>/dev/null) $(tail -c 600 "$W/Y.err")"
jq_at "$W/Y.json" '.error == null and .keyframes >= 1' || fail "the new open: $(head -c 600 "$W/Y.json")"
cue w2
pw_done W2 15 || fail "W2 ended with $RC: $(tail -c 600 "$W/W2.err")"
echo "ok: a session's end frees its place, and a new open works"
