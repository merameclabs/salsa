#!/usr/bin/env bash
# Gate 26: how an rdp session ends, black-box.
# - The RDP server goes away (SIGKILL to the shadow server): the client gets Closed{target_closed}
#   within 5 s, and the session's adapter, salsa frame and salsa encode are reaped. Its recording
#   verifies complete.
# - SIGKILL to an rdp session's salsa frame: Closed{display_failed} within 5 s. Its target's host
#   isn't known to reset in-channel (no `salsa rdp probe --epoch`), so its display isn't restarted
#   (every Windows Server needs ARC for that).
# - The client's Close: the session ends client_closed and nothing of it is left.
# - A new rdp session then opens and draws.
set -euo pipefail
source "$REPO_ROOT/checks/26-rdp-desktop/lib.sh"
trap cleanup26 EXIT

rdp_start A
rdp_start B
{
  rdp_toml dev-rdp "$A_PORT" "$A_CERT" dev-rdp-pw "$A_USER"
  rdp_toml gone-rdp "$B_PORT" "$B_CERT" gone-rdp-pw "$B_USER"
} >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"
secret dev-rdp-pw dev-rdp "$A_PASSWORD"
secret gone-rdp-pw gone-rdp "$B_PASSWORD"

# --- The server goes away --------------------------------------------------------------------------
hold_desktop G gone-rdp 60000
display_pids G
server=$(jq -r .server_pid "$B_OUT")
[[ $server =~ ^[0-9]+$ ]] || fail "testenv rdp's JSON has no server_pid: $(cat "$B_OUT")"
t0=$(stamp)
kill -KILL "$server"
probe_done G 10 || fail "the probe didn't end after the RDP server died"
(($(ms_since "$t0") <= 5000)) || fail "the session took $(ms_since "$t0") ms to end after the server died, want 5 s or less"
jq -e '.closed == "target_closed"' "$W/G.json" >/dev/null ||
  fail "after the RDP server died the client's outcome is $(cat "$W/G.json"), want closed target_closed"
gone_within 5000 "$G_PID" "$G_FRAME" "$G_ENCODE" || fail "the ended session's processes outlived it by 5 s"
complete() {
  cli verify recording verify "$G_SID" --json --state-dir "$SALSA_STATE"
  [[ $RC == 0 ]] && jq -e '.ok == true and .state == "complete"' "$W/verify.out" >/dev/null
}
wait_for 10 complete || fail "the ended session's recording isn't complete: $(cat "$W/verify.out") $(cat "$W/verify.err")"

# --- salsa frame dies ----------------------------------------------------------------------------------
hold_desktop F dev-rdp 60000
display_pids F
t0=$(stamp)
kill -KILL "$F_FRAME"
probe_done F 10 || fail "the probe didn't end after its salsa frame was killed"
(($(ms_since "$t0") <= 5000)) || fail "the session took $(ms_since "$t0") ms to end after its salsa frame was killed"
jq -e '.closed == "display_failed"' "$W/F.json" >/dev/null ||
  fail "after SIGKILL to its salsa frame the client's outcome is $(cat "$W/F.json"), want closed display_failed"
log_has "the session's display failed" "$(regex_quote "$F_SID")" 'process="?frame"?( |$)' ||
  fail "no \"the session's display failed\" line for $F_SID with process=frame"
gone_within 5000 "$F_PID" "$F_ENCODE" || fail "the session's adapter and salsa encode outlived it by 5 s"

# --- Close, then a new session -------------------------------------------------------------------------
hold_desktop C dev-rdp 1000
display_pids C
probe_done C 10 || fail "the closing probe didn't end"
jq -e '.error == null and .closed == "client_closed"' "$W/C.json" >/dev/null || fail "C: $(cat "$W/C.json")"
gone_within 5000 "$C_PID" "$C_FRAME" "$C_ENCODE" || fail "a closed session's processes outlived it by 5 s"
desktop after dev-rdp
[[ $RC == 0 ]] || fail "the probe exited $RC: $(tail -c 400 "$W/after.err")"
jq -e '.frames >= 1 and .closed == "client_closed"' "$W/after.json" >/dev/null ||
  fail "a new rdp session: $(cat "$W/after.json") $(tail -c 400 "$W/after.err")"
echo ok
