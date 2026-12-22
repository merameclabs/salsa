#!/usr/bin/env bash
# Gate 18: `recording: fail_closed` for agent sessions, black-box, through the dev stall of the
# agent session's spool (the dev endpoints answer for agent sessions). The lag starts with the first
# record after the stall: a poll's call and reply.
# - fail_closed, freeze_after_s = 5:
#   - an acting call 3.5 s after the stall works;
#   - by 6.5 s, shell_run is refused with 503 recording_behind, retryable, and starts nothing on the
#     target; an MCP shell_run is the tool error recording_behind, retryable; a poll and fs_read
#     still work; the dev endpoint says frozen;
#   - within 2 s of the resume an acting call works again, and a refused one never ran;
#   - stalled again, the session ends 10–13 s after the stall: its handle is then 410, the audit
#     entry session.closed has recording_failed, and `recording failed` is logged. The recording is
#     incomplete but valid (the stall kept its end off the disk), and holds the first freeze's
#     input_frozen and input_resumed.
# - best_effort (freeze_after_s = 5): an acting call 6.5 s into a stall works; `recording behind`
#   and `recording caught up` are logged.
set -euo pipefail
source "$REPO_ROOT/checks/18-agent-recordings-and-history/lib.sh"
trap cleanup18 EXIT

D=$W/scratch
mkdir -p "$D"
printf 'FC file\n' >"$D/fc-file.txt"
run_body() { jq -nc --arg c "$1" '{cmd: $c, login: false, yield_ms: 10000}'; }
since() { echo $(($(ms_since "$T_STALL"))); }
sleep_until() { # MS after the stall
  local left
  left=$(($1 - $(since)))
  ((left <= 0)) || sleep "$(awk -v ms="$left" 'BEGIN { printf "%.3f", ms / 1000 }')"
}

# --- fail_closed, N = 5 s ----------------------------------------------------------------------
agent_serve fc "$(printf '[recording]\nmode = "fail_closed"\nfreeze_after_s = 5')"
ar_open o1 phase18-fc
ar_act j0 POST "/sessions/$HANDLE/jobs" '{"cmd": "sleep 60", "login": false, "yield_ms": 0}'
arj j0 '.status == 201' >/dev/null || fail "starting a long job: $(cat "$W/j0.json")"
J0=$(jq -r .body.job "$W/j0.json")
spool "$ASID" true
T_STALL=$(stamp)
ar_act poll1 POST "/sessions/$HANDLE/jobs/$J0" '{"yield_ms": 0}'
arj poll1 '.status == 200' >/dev/null || fail "a poll right after the stall: $(cat "$W/poll1.json")"
sleep_until 3500
ar_act early POST "/sessions/$HANDLE/jobs" "$(run_body "touch $D/fc-early")"
d=$(since)
arj early '.status == 201' >/dev/null || fail "an acting call $d ms after the stall was refused: $(cat "$W/early.json")"
[[ -e $D/fc-early ]] || fail "the acting call $d ms after the stall didn't run"
sleep_until 6500
ar_act held POST "/sessions/$HANDLE/jobs" "$(run_body "touch $D/fc-held")"
d=$(since)
arj held '.status == 503 and .code == "recording_behind" and .retryable == true
    and (.body.error.message | test("recording is 5 s behind"))' >/dev/null ||
  fail "shell_run $d ms after the stall: want 503 recording_behind, retryable: $(cat "$W/held.json")"
ar_tool held-mcp shell_run "$(jq -nc --arg h "$HANDLE" --arg c "touch $D/fc-held-mcp" '{handle: $h, cmd: $c, login: false}')"
arj held-mcp '.status == 200 and .is_error == true and .code == "recording_behind" and .retryable == true' >/dev/null ||
  fail "an MCP shell_run while frozen: want the error recording_behind, retryable: $(cat "$W/held-mcp.json")"
ar_act held-write POST "/sessions/$HANDLE/jobs/$J0" '{"signal": "TERM"}'
arj held-write '.status == 503 and .code == "recording_behind"' >/dev/null ||
  fail "a shell_write signal while frozen: $(cat "$W/held-write.json")"
ar_act held-fs POST "/sessions/$HANDLE/fs/write" "$(jq -nc --arg p "$D/fc-new.txt" '{path: $p, content: "x", if_match: "absent"}')"
arj held-fs '.status == 503 and .code == "recording_behind"' >/dev/null || fail "an fs_write while frozen: $(cat "$W/held-fs.json")"
ar_act poll2 POST "/sessions/$HANDLE/jobs/$J0" '{"yield_ms": 0}'
arj poll2 '.status == 200 and .body.status == "running"' >/dev/null ||
  fail "a poll while frozen: $(cat "$W/poll2.json")"
ar_act read POST "/sessions/$HANDLE/fs/read" "$(jq -nc --arg p "$D/fc-file.txt" '{path: $p}')"
arj read '.status == 200' >/dev/null || fail "an fs_read while frozen: $(cat "$W/read.json")"
recstat "$ASID"
rs '.frozen == true and .stalled == true and .lag_ms >= 5000' >/dev/null ||
  fail "the dev endpoint while frozen: $(head -c 400 "$W/recstat.json")"
log_has 'recording froze input' 'lag_ms=' || fail "no 'recording froze input' line"
spool "$ASID" false
T_RESUME=$(stamp)
works() {
  ar_act after POST "/sessions/$HANDLE/jobs" "$(run_body "touch $D/fc-after")"
  arj after '.status == 201' >/dev/null
}
until_ok 2 works || fail "no acting call worked within 2 s of the resume: $(cat "$W/after.json")"
(($(ms_since "$T_RESUME") <= 2500)) || fail "actions resumed $(ms_since "$T_RESUME") ms after the spool did"
sleep 1
for f in fc-held fc-held-mcp fc-new.txt; do
  [[ ! -e $D/$f ]] || fail "an action refused while frozen ran: $D/$f exists"
done
log_has 'recording resumed input' || fail "no 'recording resumed input' line"

# Stalled again until the session ends.
mark
spool "$ASID" true
T_STALL=$(stamp)
ar_act poll3 POST "/sessions/$HANDLE/jobs/$J0" '{"yield_ms": 0}'
gone() {
  ar_act gone POST "/sessions/$HANDLE/jobs/$J0" '{"yield_ms": 0}'
  arj gone '.status == 410 and .code == "session_expired"' >/dev/null
}
until_ok 20 gone || fail "the stalled session hadn't ended 20 s after the stall: $(cat "$W/gone.json")"
d=$(since)
((d >= 10000 && d <= 13500)) || fail "the session ended about $d ms after the stall; want 10000–13000"
since_has 'recording failed' 'reason="?lag"?( |$)' || fail "no 'recording failed' line with reason lag"
ended() { audit_has session.closed "$ASID" '{"kind": "agent", "reason": "recording_failed"}'; }
until_ok 5 ended || fail "no session.closed entry with reason recording_failed for $ASID: $(tail -c 600 "$W/audit.out")"
rcli v1 verify "$ASID" --json
want_rcli v1 0
jq -e '.ok == true and .state == "incomplete"' "$W/v1.out" >/dev/null || fail "the ended recording: $(cat "$W/v1.out")"
export_jsonl "$ASID" "$W/fc.jsonl"
rec kinds "$W/fc.jsonl" | grep -qx event:input_frozen || fail "the recording has no input_frozen event"
rec kinds "$W/fc.jsonl" | grep -qx event:input_resumed || fail "the recording has no input_resumed event"
salsa_stop || fail "salsa serve didn't stop cleanly"

# --- best_effort -------------------------------------------------------------------------------
agent_serve be "$(printf '[recording]\nfreeze_after_s = 5')"
ar_open o2 phase18-be
spool "$ASID" true
T_STALL=$(stamp)
ar_act bpoll POST "/sessions/$HANDLE/jobs" "$(run_body 'echo be-1')"
arj bpoll '.status == 201' >/dev/null || fail "best_effort: a call right after the stall: $(cat "$W/bpoll.json")"
sleep_until 6500
ar_act bact POST "/sessions/$HANDLE/jobs" "$(run_body "touch $D/be-acted")"
arj bact '.status == 201' >/dev/null || fail "best_effort refused an action 6.5 s into a stall: $(cat "$W/bact.json")"
[[ -e $D/be-acted ]] || fail "best_effort: the action didn't run"
log_has 'recording behind' 'lag_ms=' || fail "no 'recording behind' line"
spool "$ASID" false
caught() { log_has 'recording caught up'; }
until_ok 5 caught || fail "no 'recording caught up' line after the resume"
echo "ok: fail_closed held agent actions at 5 s, resumed them, and ended the session at 10 s; best_effort held nothing"
