#!/usr/bin/env bash
# Gate 47: idle suspend and resume, black-box, as --dev's agent, on the test
# sshd and gate 30's fake desktops (whose logs show what reaches them).
# - An ssh session suspends after idle_ttl_ms: the log, its adapter gone, session.closed `suspended`.
#   shell_run resumes it: resumed true and ` resumed=true` once, a new session id with the same
#   handle in session.opened, and the next result without resumed.
# - A job started before a suspend is read after it.
# - A desktop suspends; an act with the old step is stale_observation and reaches nothing; observe
#   says resumed.
# - A watcher keeps a desktop from suspending; once it leaves, it suspends.
# - A person's Join resumes a suspended desktop: a key frame, a new session id; the agent's next
#   result says resumed.
# - With its desktop gone, a call is target_unavailable, twice (still suspended); with its target
#   removed, session_expired.
# - An agent kill stops the job a suspended ssh session left running on its target, through a
#   kill session, and doesn't resume the session. It comes last: the kill stays in force.
set -euo pipefail
source "$REPO_ROOT/checks/47-ephemeral-targets-rfb-ssh-over/lib.sh"
trap cleanup47 EXIT

fake_start F
fake_start F2
fake_start F3
# Command substitution drops each table's last newline: put one back between them.
watch_env "$(fake_toml fake "$F_PORT")"$'\n'"$(fake_toml fake2 "$F2_PORT")"$'\n'"$(fake_toml fake3 "$F3_PORT")"
j() { jq -cn "$@"; }
no_resumed() { # NAME
  jq -e '(.sc | has("resumed") | not) and (.line | test("resumed") | not)' "$W/$1.json" >/dev/null ||
    fail "call $1 says resumed again: $(jq -c '{sc, line}' "$W/$1.json"); the server's suspends so far: $(grep -E 'suspending it|session resumed' "$SALSA_STATE/stderr" | tail -n 6)"
}
said_resumed() { # NAME
  jq -e '.sc.resumed == true and ((.sc | keys_unsorted) | last) == "resumed" and (.line | endswith(" resumed=true"))' \
    "$W/$1.json" >/dev/null || fail "call $1 doesn't say resumed: $(jq -c '{sc, line}' "$W/$1.json")"
}

# --- 1. ssh: suspend, resume, once ---------------------------------------------------------------
# A 3 s idle_ttl_ms, so that j2 follows j1 within it even on a loaded box: a second suspend between
# them would make j2 resume again, and rightly say so.
call o1 session_open '{"target": "dev-ssh", "open_key": "s-1", "idle_ttl_ms": 3000}'
ok o1
H1=$(jq -er .sc.handle "$W/o1.json")
S1=$(sid_of "$H1")
P1=$(adapter_of "$S1")
wait_for 10 suspended "$H1" || fail "$H1 didn't suspend after its 3 s idle_ttl_ms"
wait_for 5 gone "$P1" || fail "the suspended session's adapter ($P1) still runs"
[[ $(closed_reason "$S1") == suspended ]] || fail "session.closed for $S1: '$(closed_reason "$S1")'"
call j1 shell_run "$(j --arg h "$H1" '{handle: $h, cmd: "printf back", login: false}')"
call j2 shell_run "$(j --arg h "$H1" '{handle: $h, cmd: "true", login: false}')"
ok j1
said_resumed j1
jq -e '.sc.head == "back"' "$W/j1.json" >/dev/null || fail "the resuming shell_run: $(head -c 400 "$W/j1.json")"
ok j2
no_resumed j2
wait_for 5 resumed_log "$H1" || fail "no 'agent session resumed' line for $H1"
mapfile -t sids < <(opened_sids "$H1")
((${#sids[@]} == 2)) && [[ ${sids[1]} != "$S1" ]] || fail "session.opened for $H1: ${sids[*]}"
echo "ok: an ssh session suspends, and its next call resumes it (resumed once, a new session id)"

# --- 2. A job across a suspend -------------------------------------------------------------------------
call j3 shell_run "$(j --arg h "$H1" '{handle: $h, cmd: "sleep 2; printf survived", login: false, yield_ms: 0}')"
ok j3
J3=$(jq -er .sc.job "$W/j3.json")
wait_for 10 suspended "$H1" 2 || fail "$H1 didn't suspend again with its job running on the target"
call w1 wait_event "$(j --arg h "$H1" --arg job "$J3" '{handle: $h, job: $job, timeout_ms: 10000}')"
ok w1
said_resumed w1
jq -e '((.sc.head // "") + (.sc.tail // "")) | contains("survived")' "$W/w1.json" >/dev/null ||
  fail "the job across the suspend: $(head -c 500 "$W/w1.json")"
echo "ok: a job started before a suspend is read after it"

# --- 3. A desktop: the stale act --------------------------------------------------------------------------
call o2 session_open '{"target": "fake", "open_key": "s-2", "idle_ttl_ms": 1500}'
ok o2
H2=$(jq -er .sc.handle "$W/o2.json")
STEP=$(jq -er .sc.step "$W/o2.json")
wait_for 10 suspended "$H2" || fail "the desktop $H2 didn't suspend"
N=$(($(lines "$F_EVENTS") + 1))
call a1 act "$(j --arg h "$H2" --arg s "$STEP" '{handle: $h, step: $s, actions: [{type: "click", x: 10, y: 10}], return: "none"}')"
failed_with a1 stale_observation
jq -e '.sc.message | contains("resumed since that observation")' "$W/a1.json" >/dev/null || fail "the stale act's message: $(jq -c .sc "$W/a1.json")"
sleep 1 # the fake logs what reaches it at once; a second is ample
fake_since "$F_EVENTS" "$N" | jq -e '[.[] | select(.type == "pointer" or .type == "key")] | length == 0' >/dev/null ||
  fail "the stale act reached the desktop: $(fake_since "$F_EVENTS" "$N" | head -c 400)"
call b1 observe "$(j --arg h "$H2" '{handle: $h}')"
ok b1
said_resumed b1
echo "ok: an act from before a resume is stale_observation and reaches nothing; observe says resumed"

# --- 4. A watcher keeps it awake ------------------------------------------------------------------------------
call o3 session_open '{"target": "fake2", "open_key": "s-3", "idle_ttl_ms": 1500}'
ok o3
H3=$(jq -er .sc.handle "$W/o3.json")
steps "$W/w.script" '{"wait_key": 1, "timeout_ms": 15000}' "{\"wait_file\": \"$W/w.cue\", \"timeout_ms\": 30000}" '{"close": true}'
pw_bg P "$H3" "$W/w.script"
viewer_of P >/dev/null
sleep 4 # past the 1.5 s idle_ttl_ms, twice: a watched session stays
if suspended "$H3"; then fail "a watched desktop suspended"; fi
cue w
pw_done P 15 || fail "the watcher ended with $RC"
wait_for 10 suspended "$H3" || fail "the desktop didn't suspend once its watcher left"
echo "ok: a watcher keeps a desktop from suspending; it suspends once the watcher leaves"

# --- 5. A person's Join resumes it ----------------------------------------------------------------------------
steps "$W/j.script" '{"wait_key": 1, "timeout_ms": 15000}' '{"close": true}'
pw P2 "$H3" "$W/j.script"
[[ $RC == 0 ]] || fail "a person's Join of the suspended desktop: $RC: $(tail -c 600 "$W/P2.err")"
wait_for 5 resumed_log "$H3" || fail "no 'agent session resumed' line for $H3"
mapfile -t sids < <(opened_sids "$H3")
((${#sids[@]} >= 2)) || fail "session.opened for $H3 after the Join: ${sids[*]}"
call b2 observe "$(j --arg h "$H3" '{handle: $h}')"
ok b2
said_resumed b2
echo "ok: a person's Join resumes a suspended desktop, and the agent's next result says resumed"

# --- 6. A resume that fails ----------------------------------------------------------------------------------
call o4 session_open '{"target": "fake3", "open_key": "s-4", "idle_ttl_ms": 1000}'
ok o4
H4=$(jq -er .sc.handle "$W/o4.json")
wait_for 10 suspended "$H4" || fail "$H4 didn't suspend"
kill -TERM "$F3_PID"
wait "$F3_PID" 2>/dev/null || true
call x1 observe "$(j --arg h "$H4" '{handle: $h}')"
failed_with x1 target_unavailable
call x2 observe "$(j --arg h "$H4" '{handle: $h}')"
failed_with x2 target_unavailable
"$SALSA_BIN" target remove fake3 --state-dir "$SALSA_STATE" >/dev/null 2>"$W/remove.err" || fail "salsa target remove fake3: $(cat "$W/remove.err")"
call x3 observe "$(j --arg h "$H4" '{handle: $h}')"
failed_with x3 session_expired
echo "ok: a failed resume leaves the session suspended (target_unavailable twice); a removed target ends it"

# --- 7. A kill of an agent whose session is suspended ---------------------------------------------------
MARK=$((40000 + RANDOM))
running() { pgrep -f "sleep $MARK" >/dev/null; }
call o5 session_open '{"target": "dev-ssh", "open_key": "s-5", "idle_ttl_ms": 1000}'
ok o5
H5=$(jq -er .sc.handle "$W/o5.json")
call j5 shell_run "$(j --arg h "$H5" --arg cmd "sleep $MARK" '{handle: $h, cmd: $cmd, login: false, yield_ms: 0}')"
ok j5
wait_for 10 suspended "$H5" || fail "$H5 didn't suspend with its job running"
running || fail "the job (sleep $MARK) isn't running on the target before the kill"
"$SALSA_BIN" agent kill dev --state-dir "$SALSA_STATE" >"$W/kill.out" 2>&1 ||
  fail "salsa agent kill dev: $(cat "$W/kill.out")"
grep -qE '[1-9][0-9]* jobs? stopped' "$W/kill.out" || fail "the kill stopped no job: $(cat "$W/kill.out")"
wait_for 5 eval '! running' || fail "the suspended session's job (sleep $MARK) still runs after the kill: $(cat "$W/kill.out")"
resumed_log "$H5" && fail "the kill resumed $H5: $(grep -F "$H5" "$SALSA_STATE/stderr" | tail -n 3)"
echo "ok: an agent kill stops a suspended session's running job, without resuming it"
