#!/usr/bin/env bash
# Gate 31: watching and taking over an agent's tty job, black-box, in --dev on dev-ssh, with
# `salsa-dev probe watch` as the watcher and a 2 s --session-linger.
# - A watcher joins HANDLE/JOB: Joined (channel 3, viewer), Lease, and the job's 80 x 24 screen
#   with the agent's command; one watch session (one adapter, and processes working in the job's
#   spool) runs for it.
# - Before the take-over its typing is dropped (not_controller) and reaches nothing; its Resize
#   never changes the size.
# - take_over: the person's command runs in the job; the agent's shell_write, shell_run and
#   fs_read are control_revoked. hand_back: wait_event's human_activity names the job, counts the
#   keys, and nothing the person typed is in it, in the audit or in the recording's marks; the
#   agent's screen shows the person's command.
# - The watch session ends after its watchers leave (no adapter or spool process left); two
#   concurrent joins share one; an unknown job and a job without a terminal are unknown_session; the
#   agent's session_close ends a watcher with Closed{client_closed}.
set -euo pipefail
source "$REPO_ROOT/checks/31-watch-and-take-over-live/lib.sh"
trap cleanup31 EXIT

j() { jq -nc "$@"; }
watch_env "" --session-linger 2000

spool_procs() { # JOB: how many live processes work in the job's spool (the job's own, its stream's,
  # and a watch session's: the watch command changes to it)
  local n=0 d state
  for d in /proc/[0-9]*; do
    [[ $(readlink "$d/cwd" 2>/dev/null) == "$SPOOL/$1" ]] || continue
    state=$(sed -E 's/^.*\) //' "$d/stat" 2>/dev/null | cut -d' ' -f1)
    [[ -n $state && $state != Z ]] && n=$((n + 1))
  done
  echo "$n"
}
spool_procs_are() { [[ $(spool_procs "$1") == "$2" ]]; }
step_done() { ev "$1" 'any(.[]; .type == "Step" and .step == $s)' --argjson s "$2"; }

call s1 session_open '{"target":"dev-ssh","open_key":"term-1"}'
H=$(jq -er .sc.handle "$W/s1.json")
call j1 shell_run "$(j --arg h "$H" '{handle: $h, cmd: "PS1=\"job$ \" bash --norc --noprofile -i",
  tty: true, cols: 80, rows: 24, yield_ms: 1000}')"
J=$(jq -er .sc.job "$W/j1.json")
call w0 shell_write "$(j --arg h "$H" --arg j "$J" '{handle: $h, job: $j, chars: "echo from-the-agent\n", view: "screen", yield_ms: 1000}')"
jq -e '.is_error == false and any(.sc.screen.lines[]; . == "from-the-agent")' "$W/w0.json" >/dev/null ||
  fail "the agent's command in the job: $(head -c 800 "$W/w0.json")"
AD0=$(adapters)
P0=$(spool_procs "$J")

# --- 1. Watching -------------------------------------------------------------------------------
steps "$W/t1.script" \
  '{"wait_lease": {"state": "agent", "role": "viewer"}}' \
  '{"wait": "from-the-agent"}' \
  '{"type": "ls\r"}' \
  '{"resize": [100, 40]}' \
  "{\"wait_file\": \"$W/c1.cue\", \"timeout_ms\": 120000}" \
  '{"wait_lease": {"state": "person", "role": "controller"}}' \
  '{"type": "echo PERSON-$((30+1))\r"}' \
  '{"wait": "PERSON-31", "timeout_ms": 15000}' \
  "{\"wait_file\": \"$W/c2.cue\", \"timeout_ms\": 120000}" \
  '{"wait_lease": {"state": "agent", "role": "viewer"}}' \
  '{"close": true}'
pw_bg T1 "$H/$J" "$W/t1.script"
V=$(viewer_of T1)
wait_for 15 step_done T1 '{"resize": [100, 40]}' || fail "the watcher didn't get through its first steps: $(evs T1)"
ev T1 '.[0] | .type == "Joined" and .session_id == $id and .channel == 3 and .role == "viewer"' --arg id "$H/$J" ||
  fail "the watcher's Joined: $(evs T1)"
wait_for 3 ev T1 'any(.[]; .type == "Error" and .code == "not_controller")' || fail "typing before the take-over got no not_controller: $(evs T1)"
sleep 0.5
ev T1 '[.[] | select(.type == "Diff")] | length > 0 and all(.[]; .cols == 80 and .rows == 24)' ||
  fail "the watch's size isn't the job's 80 x 24, or a Resize changed it: $(evs T1)"
call w1 shell_write "$(j --arg h "$H" --arg j "$J" '{handle: $h, job: $j, view: "screen"}')"
jq -e '.is_error == false and all(.sc.screen.lines[]; test("^job\\$ ls") | not)' "$W/w1.json" >/dev/null ||
  fail "a watcher's typing reached the job before the take-over: $(head -c 800 "$W/w1.json")"
[[ $(adapters) == $((AD0 + 1)) ]] || fail "the watch runs $(($(adapters) - AD0)) adapters, want 1"
(($(spool_procs "$J") > P0)) || fail "no watch process works in the job's spool ($(spool_procs "$J") processes, as before)"
echo "ok: the watcher sees the job's 80 x 24 screen; its typing and Resize are dropped; one watch session"

# --- 2. Take over -------------------------------------------------------------------------------
lease t1 "$H" take_over "$V"
jq -e --arg h "$H" '. == {"handle": $h, "lease": {"state": "person", "epoch": 1}, "request": null}' "$W/t1.json" >/dev/null ||
  fail "take_over: HTTP $HTTP_STATUS: $(cat "$W/t1.json")"
cue c1
wait_for 20 step_done T1 '{"wait": "PERSON-31", "timeout_ms": 15000}' || fail "the person's command didn't run in the job: $(evs T1)"
call r1 shell_write "$(j --arg h "$H" --arg j "$J" '{handle: $h, job: $j, view: "screen"}')"
call r2 shell_run "$(j --arg h "$H" '{handle: $h, cmd: "true"}')"
call r3 fs_read "$(j --arg h "$H" '{handle: $h, path: "/etc/hostname"}')"
for n in r1 r2 r3; do
  jq -e '.is_error == true and .sc.code == "control_revoked" and .sc.retryable == true' "$W/$n.json" >/dev/null ||
    fail "$n during the take-over: $(head -c 600 "$W/$n.json")"
done
echo "ok: after take_over the person's command runs in the job; the agent's calls are control_revoked"

# --- 3. Hand back -------------------------------------------------------------------------------
lease h1 "$H" hand_back
jq -e --arg h "$H" '. == {"handle": $h, "lease": {"state": "agent", "epoch": 2}, "request": null}' "$W/h1.json" >/dev/null ||
  fail "hand_back: HTTP $HTTP_STATUS: $(cat "$W/h1.json")"
cue c2
pw_done T1 15 || fail "the watcher ended with $RC: $(tail -c 800 "$W/T1.err")"
call w2 wait_event "$(j --arg h "$H" '{handle: $h}')"
jq -e --arg j "$J" '.is_error == false and .sc.event == "lease_returned" and .sc.observation == null
    and (.sc.human_activity | .took_control == true and .job == $j and .key_presses == 22
      and .pointer_presses == 0 and .pastes == 0)
    and (.line | contains(" job=" + $j + " ")) and (.line | contains("frame=") | not)' "$W/w2.json" >/dev/null ||
  fail "wait_event after the hand-back: $(head -c 1000 "$W/w2.json")"
if grep -q PERSON "$W/w2.json"; then fail "wait_event's answer holds what the person typed"; fi
call w3 shell_write "$(j --arg h "$H" --arg j "$J" '{handle: $h, job: $j, view: "screen"}')"
jq -e 'any(.sc.screen.lines[]; . == "PERSON-31")' "$W/w3.json" >/dev/null ||
  fail "the agent's screen doesn't show the person's command: $(head -c 800 "$W/w3.json")"
lease_entries "$W/entries.json" "$H"
jq -e --arg j "$J" '. == [["take_over", "person", 1, "dev", $j], ["hand_back", "agent", 2, "dev", null]]' "$W/entries.json" >/dev/null ||
  fail "the session.lease entries: $(cat "$W/entries.json")"
if grep -q PERSON "$W/lease-audit.json"; then fail "the audit log holds what the person typed"; fi
echo "ok: hand_back; human_activity names the job and counts 22 keys, with none of them; the agent sees the result"

# --- 4. The watch session's end; two joins share one ---------------------------------------------
wait_for 10 adapters_are "$AD0" || fail "the watch session's adapter outlived its linger: $(adapters) adapters, want $AD0"
wait_for 5 spool_procs_are "$J" "$P0" || fail "the watch's processes outlived it: $(spool_procs "$J") in the job's spool, want $P0"
steps "$W/t23.script" '{"wait_lease": {"state": "agent", "role": "viewer"}}' "{\"wait_file\": \"$W/c3.cue\", \"timeout_ms\": 60000}" '{"close": true}'
pw_bg T2 "$H/$J" "$W/t23.script"
pw_bg T3 "$H/$J" "$W/t23.script"
viewer_of T2 >/dev/null
viewer_of T3 >/dev/null
[[ $(adapters) == $((AD0 + 1)) ]] || fail "two concurrent watchers run $(($(adapters) - AD0)) watch sessions, want 1"
cue c3
pw_done T2 15 || fail "watcher T2 ended with $RC"
pw_done T3 15 || fail "watcher T3 ended with $RC"
echo "ok: the watch session ends after its watchers leave, with its processes; concurrent joins share one"

# --- 5. Refusals, and the agent's close ---------------------------------------------------------
steps "$W/none.script" '{"close": true}'
pw U1 "$H/j-000000000000000000000000" "$W/none.script" --expect-error unknown_session
[[ $RC == 0 ]] || fail "an unknown job: $(cat "$W/U1.out" "$W/U1.err" | head -c 600)"
call j2 shell_run "$(j --arg h "$H" '{handle: $h, cmd: "sleep 300", yield_ms: 0}')"
J2=$(jq -er .sc.job "$W/j2.json")
pw U2 "$H/$J2" "$W/none.script" --expect-error unknown_session
[[ $RC == 0 ]] || fail "a job without a terminal: $(cat "$W/U2.out" "$W/U2.err" | head -c 600)"
steps "$W/t4.script" '{"wait_closed": true, "timeout_ms": 20000}'
pw_bg T4 "$H/$J" "$W/t4.script"
viewer_of T4 >/dev/null
call c1 session_close "$(j --arg h "$H" '{handle: $h}')"
pw_done T4 20 || fail "the watcher didn't end with the agent's session: $RC: $(tail -c 600 "$W/T4.err")"
ev T4 'any(.[]; .type == "Closed" and .reason == "client_closed")' || fail "the watcher's Closed: $(evs T4)"
SID=$(sid_of "$H")
complete() {
  "$SALSA_BIN" recording verify "$SID" --json --state-dir "$SALSA_STATE" >"$W/verify.json" 2>"$W/verify.err" &&
    jq -e '.ok == true and .state == "complete"' "$W/verify.json" >/dev/null
}
wait_for 10 complete || fail "the agent's recording isn't complete: $(cat "$W/verify.json" "$W/verify.err" 2>/dev/null)"
"$SALSA_BIN" recording export "$SID" --format jsonl --state-dir "$SALSA_STATE" >"$W/rec.jsonl" ||
  fail "salsa recording export $SID failed"
jq -e -s --arg j "$J" '[.[] | select(.kind? == "event" and .event == "lease") | [.op, .state, .epoch, .by, .job]]
  == [["take_over", "person", 1, "dev", $j], ["hand_back", "agent", 2, "dev", null]]' "$W/rec.jsonl" >/dev/null ||
  fail "the agent recording's lease marks: $(jq -c 'select(.kind? == "event")' "$W/rec.jsonl" | head -c 800)"
if jq -c 'select(.kind? == "event")' "$W/rec.jsonl" | grep -q PERSON; then fail "a mark holds what the person typed"; fi
echo "ok: unknown and non-tty jobs refused; the agent's close ends the watcher; the recording's marks"
