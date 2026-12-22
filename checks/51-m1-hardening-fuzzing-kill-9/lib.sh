# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 51's helpers for the kill -9 checks and the demo, on top of gate 49's (`broker_pid`,
# `brokers`, `encode_of`, `SOFT`), which bring 45's, 31's (`watch_env`), 30's, 29's
# (`audit_entries`), 25's (`display_of`, `video_toml`), 24's (vnc testenvs, `hold_desktop`,
# `desktop`, `probe_done`), 23's (`make_cgroup`, `remove_cgroup`), 09's (`children`, `tree_role`,
# `adapter_of`, `term_probe_bg`, `log_has`, `regex_quote`, `gone_within`), 05's (`cli`,
# `want_rc`, `wait_for`, `target_kill`) and 00's (`salsa_start` with SALSA_KEEP_STATE=1):
#
#   C51                       this directory
#   K9_TOKEN                  a token of this run, in every marker its jobs print
#   k9_toml                   gate 49's stand-in [gpu] with sessions = 1, and dev-vnc and dev-vnc2
#                             on the vnc testenvs A and Z (vnc_start A and Z first)
#   term_bg NAME STEP...      `salsa-dev probe term` on dev-ssh in the background with these JSON
#                             steps (each one line), by gate 09's term_probe_bg; sets NAME_SID,
#                             NAME_PID (its adapter), NAME_PROBE and NAME_DIR
#   term_echo NAME            a new terminal on dev-ssh, in the foreground: it types an echo and
#                             waits for its output; fails unless it did. Sets TERM_ECHO_SID
#   term_closed NAME REASON   waits (up to 5 s) for the background terminal NAME's probe to end, and
#                             fails unless its client got Closed with REASON
#   audit_reasons FILE        after audit_entries FILE: `SUBJECT ACTION REASON` per session entry
#   closes_of FILE SID        how many session.closed entries FILE has for SID
#   closed_with FILE SID REASON   true when SID's one session.closed has REASON
#   rec_verify SID FILE       `salsa recording verify SID --json` into FILE; fails unless it exits 0
#   rec_state SID STATE       rec_verify, then fails unless .ok and .state == STATE
#   verify_logs               `salsa audit verify` and `salsa anchor verify` exit 0
#   cleanup51                 the EXIT trap: the test sshd's processes, then gate 49's cleanup
source "$REPO_ROOT/checks/49-gpu-encode-broker/lib.sh"

C51="$REPO_ROOT/checks/51-m1-hardening-fuzzing-kill-9"
K9_TOKEN=k9$(od -An -N4 -tx4 /dev/urandom | tr -d ' ')

k9_toml() {
  printf '[gpu]\nbackend = "software"\nsessions = 1\n\n'
  video_toml dev-vnc "$A_PORT"
  video_toml dev-vnc2 "$Z_PORT"
}

term_bg() { # NAME STEP...
  local name=$1
  shift
  HOLD_TARGET=dev-ssh term_probe_bg "$name" 15 "$@"
}

# The steps of a terminal that echoes: the prompt, then `echo K9''OK-NAME`, whose output (K9OK-NAME)
# only the shell's echo prints.
echo_steps() { # NAME
  printf '%s\n' '{"wait_prompt": true, "timeout_ms": 15000}' \
    "{\"type\": \"echo K9''OK-$1\\r\"}" "{\"wait\": \"K9OK-$1\", \"timeout_ms\": 15000}"
}

term_echo() { # NAME
  local dir
  dir=$(mktemp -d "$W/echo-$1.XXXXXX")
  echo_steps "$1" >"$dir/script.jsonl"
  "$DEV" probe term --url "$SALSA_SWP" --insecure --target dev-ssh \
    --script "$dir/script.jsonl" --out "$dir" >"$dir/probe.out" 2>"$dir/probe.err" ||
    fail "a new terminal ($1) didn't echo: $(tail -c 800 "$dir/probe.err")"
  TERM_ECHO_SID=$(jq -r .session_id "$dir/session.json")
}

term_closed() { # NAME REASON
  local probe_var="${1}_PROBE" dir_var="${1}_DIR" reason
  gone_within 5000 "${!probe_var}" || fail "$1's client was still open 5 s after the kill"
  wait "${!probe_var}" 2>/dev/null || true
  reason=$(jq -rs 'map(select(.type == "Closed")) | .[0].reason // "none"' "${!dir_var}/events.jsonl" 2>/dev/null || echo none)
  [[ $reason == "$2" ]] || fail "$1's client got Closed $reason, want $2: $(tail -c 400 "${!dir_var}/probe.err")"
}

audit_reasons() { # FILE
  jq -r '.entries[] | select(.action | startswith("session.")) |
    "\(.subject) \(.action) \(.detail.reason // "-")"' "$1"
}

closes_of() { # FILE SID
  jq --arg s "$2" '[.entries[] | select(.subject == $s and .action == "session.closed")] | length' "$1"
}

closed_with() { # FILE SID REASON
  jq -e --arg s "$2" --arg r "$3" \
    '[.entries[] | select(.subject == $s and .action == "session.closed")] |
     length == 1 and .[0].detail.reason == $r' "$1" >/dev/null
}

rec_verify() { # SID FILE
  "$SALSA_BIN" recording verify "$1" --json --state-dir "$SALSA_STATE" >"$2" 2>"$2.err" ||
    fail "salsa recording verify $1 exited $?: $(head -c 400 "$2") $(head -c 400 "$2.err")"
}

rec_state() { # SID STATE
  rec_verify "$1" "$W/rec-$1.json"
  jq -e --arg s "$2" '.ok == true and .state == $s' "$W/rec-$1.json" >/dev/null ||
    fail "recording $1: $(head -c 400 "$W/rec-$1.json"), want ok and $2"
}

verify_logs() {
  "$SALSA_BIN" audit verify --state-dir "$SALSA_STATE" >"$W/audit-verify.out" 2>&1 ||
    fail "salsa audit verify: $(cat "$W/audit-verify.out")"
  "$SALSA_BIN" anchor verify --state-dir "$SALSA_STATE" >"$W/anchor-verify.out" 2>&1 ||
    fail "salsa anchor verify: $(cat "$W/anchor-verify.out")"
}

cleanup51() {
  target_kill 2>/dev/null || true
  cleanup49
}
