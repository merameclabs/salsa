#!/usr/bin/env bash
# Gate 16: `recording: fail_closed` through the dev stall, black-box. The stall makes the adapter's
# recorder write and sync nothing, as a hung disk would; the first output after it starts the lag.
# - fail_closed, freeze_after_s = 5:
#   - not frozen at about 3.6 s of lag, frozen by 6.6 s; the controller gets the `recording` notice,
#     blocked, 5–6.6 s after the stall; a command typed while frozen never runs, even after the
#     resume; within 2 s of the resume the notice says allowed, and a new command runs; the log
#     and the recording (input_frozen, input_resumed, the cast's markers) say so;
#   - stalled again: Closed{recording_failed} 10–13 s after the stall, the adapter gone,
#     `recording failed` (reason lag) logged, and the recording incomplete but valid.
# - fail_closed at the default 30 s: not frozen at about 27 s of lag, frozen by 32 s.
# - best_effort (freeze_after_s = 5): never frozen; a command typed during the stall runs;
#   `recording behind` and `recording caught up` logged; after the resume nothing is pending or
#   lost, and the recording holds everything.
set -euo pipefail
source "$REPO_ROOT/checks/16-terminal-recording-and-playback/lib.sh"
trap cleanup16 EXIT

complete() { # SID
  rcli "v-$1" verify "$1" --json
  [[ $RC == 0 ]] && jq -e '.state == "complete"' "$W/v-$1.out" >/dev/null
}
# t_of NAME FILTER: the t_ms of NAME's first event matching FILTER, in whole milliseconds (the probe
# logs fractions, and bash's arithmetic takes integers).
t_of() {
  local t
  t=$(events "$1" "select($2) | .t_ms | floor" | head -n 1)
  [[ -n $t ]] || fail "$1 has no event matching $2: $(events "$1" | tail -n 5)"
  echo "$t"
}
STALL='{"spool": "stall"}'
RESUME='{"spool": "resume"}'
SETTLE='{"sleep_ms": 600}'

# --- fail_closed, N = 5 s ----------------------------------------------------------------------
rec_serve fc5 "$(printf '[recording]\nmode = "fail_closed"\nfreeze_after_s = 5')"
M1=$W/frozen-typed
M2=$W/resumed-typed
term_run f1 '{"wait_prompt": true}' "$(ty "printf 'PRE-%s\n' OK")" "$(waitfor PRE-OK)" "$SETTLE" \
  '{"dev": "recording", "save": "before"}' "$STALL" "$(ty "printf 'X-%s\n' ONE")" "$(waitfor X-ONE)" \
  '{"sleep_ms": 3500}' '{"dev": "recording", "save": "at4"}' '{"sleep_ms": 3000}' \
  '{"dev": "recording", "save": "at7"}' "$(ty "touch $M1")" '{"sleep_ms": 500}' "$RESUME" '{"sleep_ms": 1500}' \
  '{"dev": "recording", "save": "resumed"}' "$(ty "touch $M2; printf 'POST-%s\n' OK")" "$(waitfor POST-OK)" \
  "$(ty exit)" '{"wait_closed": true}'
SID=$(sid_of f1)
saved f1 before '.frozen == false and .stalled == false and .mode == "fail_closed" and .freeze_after_s == 5' >/dev/null ||
  fail "before the stall: $(cat "$W/f1/before.json")"
saved f1 at4 '.frozen == false and .stalled == true and .lag_ms >= 3000' >/dev/null ||
  fail "at about 3.6 s of lag, want not frozen: $(cat "$W/f1/at4.json")"
saved f1 at7 '.frozen == true and .stalled == true and .lag_ms >= 5000' >/dev/null ||
  fail "at about 6.6 s of lag, want frozen: $(cat "$W/f1/at7.json")"
saved f1 resumed '.frozen == false and .stalled == false and .pending_bytes == 0' >/dev/null ||
  fail "after the resume: $(cat "$W/f1/resumed.json")"
[[ ! -e $M1 ]] || fail "a command typed while input was frozen ran"
[[ -e $M2 ]] || fail "a command typed after the resume didn't run"
actions=$(events f1 'select(.type == "Notice" and .kind == "recording") | .action' | tr -d '"' | tr '\n' ' ')
[[ $actions == "blocked allowed " ]] || fail "the recording notices were '$actions'; want blocked, then allowed"
t_stall=$(t_of f1 '.type == "Spool" and .stall == true')
t_resume=$(t_of f1 '.type == "Spool" and .stall == false')
t_blocked=$(t_of f1 '.type == "Notice" and .kind == "recording" and .action == "blocked"')
t_allowed=$(t_of f1 '.type == "Notice" and .kind == "recording" and .action == "allowed"')
d=$((t_blocked - t_stall))
((d >= 5000 && d <= 6600)) || fail "input froze $d ms after the stall; want 5000–6600"
d=$((t_allowed - t_resume))
((d >= 0 && d <= 2000)) || fail "input resumed $d ms after the spool did; want at most 2000"
log_has 'recording froze input' 'lag_ms=' || fail "no 'recording froze input' line"
log_has 'recording resumed input' || fail "no 'recording resumed input' line"
until_ok 10 complete "$SID" || fail "the fail-closed session's recording isn't complete: $(cat "$W/v-$SID.out")"
export_jsonl "$SID" "$W/f1.jsonl"
rec kinds "$W/f1.jsonl" | grep -qx event:input_frozen || fail "the recording has no input_frozen event"
rec kinds "$W/f1.jsonl" | grep -qx event:input_resumed || fail "the recording has no input_resumed event"
rcli f1cast export "$SID"
want_rcli f1cast 0
rec cast "$W/f1cast.out" "$W/f1.o" >"$W/f1cast.json"
jq -e 'any(.markers[]; startswith("input paused: the recording was")) and any(.markers[]; . == "input resumed")' \
  "$W/f1cast.json" >/dev/null || fail "the cast's markers are $(jq -c .markers "$W/f1cast.json")"

# Stalled again until the session ends.
mark
term_run f2 '{"wait_prompt": true}' "$SETTLE" "$STALL" "$(ty "printf 'Y-%s\n' ONE")" "$(waitfor Y-ONE)" \
  '{"wait_closed": true, "timeout_ms": 20000}'
SID2=$(sid_of f2)
t_stall=$(t_of f2 '.type == "Spool" and .stall == true')
t_closed=$(t_of f2 '.type == "Closed"')
reason=$(events f2 'select(.type == "Closed") | .reason' | head -n 1 | tr -d '"')
[[ $reason == recording_failed ]] || fail "the stalled session closed with '$reason', want recording_failed"
d=$((t_closed - t_stall))
((d >= 10000 && d <= 13000)) || fail "the session ended $d ms after the stall; want 10000–13000"
t_blocked=$(t_of f2 '.type == "Notice" and .kind == "recording" and .action == "blocked"')
((t_blocked < t_closed)) || fail "input wasn't frozen before the session ended"
no_adapter() { [[ -z $(adapter_pid "$1") ]]; }
until_ok 5 no_adapter "$SID2" || fail "the adapter of $SID2 is still running after recording_failed"
since_has 'recording failed' 'reason="?lag"?( |$)' || fail "no 'recording failed' line with reason lag"
rcli v2 verify "$SID2" --json
want_rcli v2 0
jq -e '.ok == true and .state == "incomplete"' "$W/v2.out" >/dev/null || fail "the ended recording: $(cat "$W/v2.out")"
salsa_stop || fail "salsa serve didn't stop cleanly"

# --- fail_closed, the default N = 30 s ---------------------------------------------------------
rec_serve fc30 "$(printf '[recording]\nmode = "fail_closed"')"
term_run f3 '{"wait_prompt": true}' "$SETTLE" "$STALL" "$(ty "printf 'Z-%s\n' ONE")" "$(waitfor Z-ONE)" \
  '{"sleep_ms": 26800}' '{"dev": "recording", "save": "at27"}' '{"sleep_ms": 5000}' \
  '{"dev": "recording", "save": "at32"}' "$RESUME" '{"sleep_ms": 1500}' '{"dev": "recording", "save": "res"}' \
  "$(ty exit)" '{"wait_closed": true}'
saved f3 at27 '.frozen == false and .freeze_after_s == 30' >/dev/null || fail "at about 27 s of lag: $(cat "$W/f3/at27.json")"
saved f3 at32 '.frozen == true' >/dev/null || fail "at about 32 s of lag, want frozen: $(cat "$W/f3/at32.json")"
saved f3 res '.frozen == false' >/dev/null || fail "after the resume: $(cat "$W/f3/res.json")"
salsa_stop || fail "salsa serve didn't stop cleanly"

# --- best_effort ------------------------------------------------------------------------------
rec_serve be "$(printf '[recording]\nfreeze_after_s = 5')"
M3=$W/best-effort-typed
term_run f4 '{"wait_prompt": true}' "$SETTLE" "$STALL" "$(ty "printf 'B-%s\n' ONE")" "$(waitfor B-ONE)" \
  '{"sleep_ms": 6500}' '{"dev": "recording", "save": "at7"}' "$(ty "touch $M3; printf 'B-%s\n' TWO")" \
  "$(waitfor B-TWO)" "$RESUME" '{"sleep_ms": 1500}' '{"dev": "recording", "save": "res"}' "$(ty exit)" \
  '{"wait_closed": true}'
SID4=$(sid_of f4)
saved f4 at7 '.mode == "best_effort" and .frozen == false and .stalled == true and .lag_ms >= 6000' >/dev/null ||
  fail "best_effort at about 6.5 s of lag: $(cat "$W/f4/at7.json")"
saved f4 res '.pending_bytes == 0 and .lag_ms == 0 and .lost_records == 0' >/dev/null ||
  fail "best_effort after the resume: $(cat "$W/f4/res.json")"
[[ -e $M3 ]] || fail "best_effort: a command typed during the stall didn't run"
[[ -z $(events f4 'select(.type == "Notice" and .kind == "recording")') ]] || fail "best_effort froze input"
log_has 'recording behind' 'lag_ms=' || fail "no 'recording behind' line"
log_has 'recording caught up' || fail "no 'recording caught up' line"
until_ok 10 complete "$SID4" || fail "the best_effort recording isn't complete: $(cat "$W/v-$SID4.out")"
export_jsonl "$SID4" "$W/f4.jsonl"
rec bytes "$W/f4.jsonl" output >"$W/f4.out"
grep -qaF B-ONE "$W/f4.out" && grep -qaF B-TWO "$W/f4.out" || fail "best_effort lost output recorded during the stall"
echo "ok: fail_closed froze at 5 s and 30 s, resumed, and ended at 10 s; best_effort only reported the lag"
