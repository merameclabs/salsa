#!/usr/bin/env bash
# Gate 51: kill -9 of a session's processes, the server staying up, in --dev with the test sshd,
# two 1024x768 vnc testenvs and gate 49's stand-in `[gpu]` with sessions = 1 (a person's first
# desktop attaches to the broker; the next gets its own salsa encode). For each, SIGKILL, then
# within 5 s:
# 1. a terminal's adapter: its client gets Closed adapter_failed; a second terminal keeps echoing;
#    a new terminal opens and echoes;
# 2. `salsa frame` of a desktop with its own `salsa encode`: the desktop restarts its display
#    processes and goes on, with no session.closed; a new desktop gets its first V frame;
# 3. `salsa encode` of a desktop with its own: the same;
# 4. the broker, a desktop attached to it: serve logs `gpu broker exited`, the desktop goes on
#    with a `salsa encode` of its own, the broker is started again, and a new desktop attaches to
#    it and gets its first V frame.
# After the terminal's, the audit log has the session's one session.closed with that reason, and
# its recording verifies incomplete. At the end `salsa audit verify` and `salsa anchor verify`
# exit 0.
set -euo pipefail
# shellcheck source=lib.sh
source "$REPO_ROOT/checks/51-m1-hardening-fuzzing-kill-9/lib.sh"
trap cleanup51 EXIT

vnc_start A --size 1024x768
vnc_start Z --size 1024x768
watch_env "$(k9_toml)"
broker_pid >/dev/null

# After a session's kill: its one session.closed has REASON, and its recording verifies STATE.
ended() { # SID REASON STATE
  local closed
  closed() {
    audit_entries "$W/audit.json"
    closed_with "$W/audit.json" "$1" "$2"
  }
  wait_for 5 closed "$1" "$2" ||
    fail "session $1: the audit log's closes are $(audit_reasons "$W/audit.json" | grep -F "$1" | paste -sd';'), want one session.closed $2"
  rec_state "$1" "$3"
}

# A new desktop on TARGET gets its first V frame.
new_desktop() { # NAME TARGET
  desktop "$1" "$2" --egress v
  [[ $RC == 0 ]] && first_v "$1" ||
    fail "a new desktop ($1) on $2 got no first V frame: $(head -c 600 "$W/$1.json") $(tail -c 400 "$W/$1.err")"
}

# The desktop probe NAME got a keyframe over V.
first_v() { # NAME
  jq -e '.egress == "v" and .keyframes >= 1' "$W/$1.json" >/dev/null
}

# --- 1. A terminal's adapter --------------------------------------------------------------------
term_bg T1 '{"wait_prompt": true, "timeout_ms": 15000}' '{"sleep_ms": 120000}'
# T2 types an echo 4 s after its prompt, after T1's kill, and waits for its output.
term_bg T2 '{"wait_prompt": true, "timeout_ms": 15000}' '{"sleep_ms": 4000}' \
  "{\"type\": \"echo K9''OK-second\\r\"}" '{"wait": "K9OK-second", "timeout_ms": 15000}'
kill -KILL "$T1_PID"
term_closed T1 adapter_failed
wait "$T2_PROBE" || fail "the second terminal stopped echoing after the first's adapter died: $(tail -c 800 "$T2_DIR/probe.err")"
ended "$T1_SID" adapter_failed incomplete
term_echo after-adapter
echo "ok: a terminal's adapter: adapter_failed, the other terminal echoes, a new one opens"

# A desktop whose display process ROLE (OLD, or none: the broker) was killed restarts it and goes
# on: the edge logs the restart, a new ROLE runs, its stats count the restart and the new encoder's
# access units, its probe is still open, and it has no session.closed.
desk_restarted() { # NAME SID ROLE OLD
  local now
  wait_for 5 log_has "the session's display restarts" "$(regex_quote "$2")" "process=\"?$3\"?( |\$)" ||
    fail "$1 ($2): no \"the session's display restarts\" line with process=$3"
  renewed() {
    now=$(display_of "$3" "$2") && [[ $now != "$4" ]]
  }
  wait_for 5 renewed "$1" "$2" "$3" "$4" || fail "$1 ($2) has no new 'salsa $3' 5 s after the kill"
  flowing() {
    dev_stats "$2" "$W/r$1.json" &&
      jq -e '.video.restart.restarts == 1 and .video.encode.frames > 0' "$W/r$1.json" >/dev/null
  }
  wait_for 5 flowing "$1" "$2" ||
    fail "$1 made no access unit after its restart: $(jq -c '{restart: .video.restart, encode: .video.encode}' "$W/r$1.json" | head -c 600)"
  local probe_var="${1}_PROBE"
  alive "${!probe_var}" || fail "$1's client closed after the kill: $(head -c 400 "$W/$1.json")"
  audit_entries "$W/audit.json"
  [[ $(closes_of "$W/audit.json" "$2") == 0 ]] ||
    fail "$1 ($2) was closed: $(audit_reasons "$W/audit.json" | grep -F "$2" | paste -sd';')"
}

# --- 2. salsa frame of a desktop with its own salsa encode ------------------------------------------
hold_desktop D1 dev-vnc 300000 --egress v
wait_for 5 log_has 'display attached' "$(regex_quote "$D1_SID")" 'process="?broker"?( |$)' ||
  fail "D1 ($D1_SID) wasn't attached to the broker"
hold_desktop D2 dev-vnc2 120000 --egress v
wait_for 5 encode_of "$D2_SID" || fail "D2 ($D2_SID) has no 'salsa encode' of its own (the broker full)"
F2=$(display_of frame "$D2_SID")
kill -KILL "$F2"
desk_restarted D2 "$D2_SID" frame "$F2"
new_desktop N2 dev-vnc2
echo "ok: salsa frame: restarted, the desktop goes on; a new desktop gets its first V frame"

# --- 3. salsa encode of a desktop with its own --------------------------------------------------------
hold_desktop D3 dev-vnc2 120000 --egress v
wait_for 5 encode_of "$D3_SID" || fail "D3 ($D3_SID) has no 'salsa encode' of its own (the broker full)"
E3=$(display_of encode "$D3_SID")
kill -KILL "$E3"
desk_restarted D3 "$D3_SID" encode "$E3"
new_desktop N3 dev-vnc2
echo "ok: salsa encode: restarted, the desktop goes on; a new desktop gets its first V frame"

# --- 4. The broker, with D1 attached ------------------------------------------------------------------
B1=$(broker_pid)
kill -KILL "$B1"
wait_for 5 log_has 'gpu broker exited' || fail "no 'gpu broker exited' line"
desk_restarted D1 "$D1_SID" encode none
ready_again() { (($(log_count 'gpu broker ready') >= 2)); }
wait_for 5 ready_again || fail "the broker wasn't started again within 5 s"
hold_desktop N4 dev-vnc 8000 --egress v
wait_for 5 log_has 'display attached' "$(regex_quote "$N4_SID")" 'process="?broker"?( |$)' ||
  fail "N4 ($N4_SID), opened once the broker was started again, wasn't attached to it"
probe_done N4 30 || fail "N4's probe didn't end"
first_v N4 || fail "N4 got no first V frame: $(head -c 600 "$W/N4.json")"
echo "ok: the broker: D1 restarted on its own salsa encode, the broker started again, a new desktop on it"

verify_logs
echo "ok: audit verify and anchor verify"
