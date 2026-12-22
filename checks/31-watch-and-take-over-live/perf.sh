#!/usr/bin/env bash
# Gate 31's measure, with release builds and salsa serve --dev, an x11vnc testenv (1024 x 768), the
# fake desktop and dev-ssh, through `salsa-dev probe watch`:
# - first_frame_ms: 20 V watchers of an agent's x11vnc session, one after another, from Join to
#   the first VideoFrame (each probe's t_ms);
# - job_screen_ms: 10 tty jobs, each watched once (a new watch session each), from Join to a
#   screen showing the job's text (the wait step's t_ms);
# - echo_ms: 50 keys from the lease holder into a tty job running `cat` (its terminal echoes each
#   key), from the key sent to the screen showing it (the probe's Echo events);
# - revoke_ms: 20 take-overs of the fake desktop's agent session, each while an act holds Shift in
#   a 5 s wait: the take_over request's round trip (agent_session_lease, curl's time_total), whose
#   answer comes after the act stopped and released Shift.
# One JSON object on stdout: each {p50, p95, n}, in ms.
set -euo pipefail
source "$REPO_ROOT/checks/31-watch-and-take-over-live/lib.sh"
trap cleanup31 EXIT

j() { jq -nc "$@"; }
SHIFT=65505

{
  fake_start F
  vnc_start V
  watch_env "$(
    fake_toml fake "$F_PORT"
    vnc_toml dev-vnc "$V_PORT"
  )" --session-linger 1000
} >&2

: >"$W/first_frame"
: >"$W/job_screen"
: >"$W/echo"
: >"$W/revoke"

# 1. A V watcher's first frame.
call ov session_open '{"target":"dev-vnc","open_key":"perf-v"}'
HV=$(jq -er .sc.handle "$W/ov.json")
steps "$W/ff.script" '{"wait_video": 1}' '{"close": true}'
for i in $(seq 1 20); do
  pw "ff$i" "$HV" "$W/ff.script"
  [[ $RC == 0 ]] || fail "watcher $i of the vnc session: $(tail -c 600 "$W/ff$i.err")"
  jq -s '[.[] | select(.type == "VideoFrame")][0].t_ms' "$W/ff$i/events.jsonl" >>"$W/first_frame"
  sleep 0.3 # the watcher has gone, and the encoder is held again
done

# 2. A tty job's first screen, a new watch session each.
call os session_open '{"target":"dev-ssh","open_key":"perf-s"}'
HS=$(jq -er .sc.handle "$W/os.json")
for i in $(seq 1 10); do
  call "pj$i" shell_run "$(j --arg h "$HS" --arg c "printf 'ready-$i\\n'; exec cat" '{handle: $h, cmd: $c, tty: true, cols: 80, rows: 24, yield_ms: 300}')"
  J=$(jq -er .sc.job "$W/pj$i.json")
  steps "$W/js$i.script" "{\"wait\": \"ready-$i\"}" '{"close": true}'
  pw "js$i" "$HS/$J" "$W/js$i.script"
  [[ $RC == 0 ]] || fail "the watch of job $i: $(tail -c 600 "$W/js$i.err")"
  jq -s --arg s "ready-$i" '[.[] | select(.type == "Step" and .step.wait == $s)][0].t_ms' "$W/js$i/events.jsonl" >>"$W/job_screen"
  # End the job, so that the session's job slots (MaxSessions - 1) never run out.
  call "pk$i" shell_write "$(j --arg h "$HS" --arg j "$J" '{handle: $h, job: $j, signal: "INT", yield_ms: 1000}')"
done

# 3. The holder's keys into `cat`.
call pe shell_run "$(j --arg h "$HS" '{handle: $h, cmd: "exec cat", tty: true, cols: 80, rows: 24, yield_ms: 300}')"
JE=$(jq -er .sc.job "$W/pe.json")
steps "$W/echo.script" '{"wait_lease": {"state": "agent", "role": "viewer"}}' '{"lease": "take_over"}' \
  '{"wait_lease": {"state": "person", "role": "controller"}}' '{"echo_keys": 50}' '{"lease": "hand_back"}' '{"close": true}'
pw ek "$HS/$JE" "$W/echo.script"
[[ $RC == 0 ]] || fail "the echo probe: $(tail -c 800 "$W/ek.err")"
jq -c 'select(.type == "Echo") | .ms' "$W/ek/events.jsonl" >>"$W/echo"

# 4. The revoke of an act in progress.
call of session_open '{"target":"fake","open_key":"perf-f"}'
HF=$(jq -er .sc.handle "$W/of.json")
steps "$W/rv.script" '{"wait_lease": {"state": "agent", "role": "viewer"}}' "{\"wait_file\": \"$W/rv.cue\", \"timeout_ms\": 600000}" '{"close": true}'
pw_bg RV "$HF" "$W/rv.script"
VW=$(viewer_of RV)
key_seen() { # FROM DOWN
  tail -n "+$1" "$F_EVENTS" | jq -e -s --argjson k "$SHIFT" --argjson d "$2" 'any(.[]; .type == "key" and .keysym == $k and .down == $d)' >/dev/null
}
for i in $(seq 1 20); do
  N=$(($(lines "$F_EVENTS") + 1))
  # A call_id of its own: the revoked act of the round before is remembered, and the same call
  # within 2 s would be its replay.
  desk call act "$(j --arg h "$HF" --arg c "rv-$i" '{handle: $h, call_id: $c, actions: [{type: "key_down", key: "shift"}, {type: "wait", ms: 5000}], return: "none"}')" \
    >"$W/rv-act$i.json" 2>"$W/rv-act$i.err" &
  act=$!
  wait_for 5 key_seen "$N" true || fail "round $i: the act's Shift never reached the fake desktop"
  t=$(curl -sS -k -o "$W/rv$i.json" -w '%{time_total}' -X POST -H "Origin: $SALSA_URL" -H 'Sec-Fetch-Site: same-origin' \
    -H 'Content-Type: application/json' --data-binary "$(j --arg v "$VW" '{op: "take_over", viewer: $v}')" \
    "$SALSA_URL/api/v1/me/agent-sessions/$HF/lease") || fail "round $i: the take_over request failed"
  jq -e '.lease.state == "person"' "$W/rv$i.json" >/dev/null || fail "round $i: take_over answered $(head -c 300 "$W/rv$i.json")"
  awk -v t="$t" 'BEGIN { printf "%.3f\n", t * 1000 }' >>"$W/revoke"
  wait_for 1 key_seen "$N" false || fail "round $i: Shift wasn't released after the take-over"
  wait "$act" || true
  jq -e '.sc.code == "control_revoked"' "$W/rv-act$i.json" >/dev/null || fail "round $i: the act answered $(head -c 300 "$W/rv-act$i.json")"
  lease "rh$i" "$HF" hand_back
  [[ $HTTP_STATUS == 200 ]] || fail "round $i: hand_back: HTTP $HTTP_STATUS"
done
cue rv
pw_done RV 15 || true

summary() { # FILE
  jq -s 'map(select(. != null)) | sort | {p50: .[((length - 1) * 50 / 100 | floor)], p95: .[((length - 1) * 95 / 100 | floor)], n: length}' "$1"
}
jq -n --argjson ff "$(summary "$W/first_frame")" --argjson js "$(summary "$W/job_screen")" \
  --argjson ec "$(summary "$W/echo")" --argjson rv "$(summary "$W/revoke")" \
  '{first_frame_ms: $ff, job_screen_ms: $js, echo_ms: $ec, revoke_ms: $rv}'
