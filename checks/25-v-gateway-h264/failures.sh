#!/usr/bin/env bash
# Gate 25: a display process's death: the session restarts its display processes at the next Epoch
# and goes on.
# - SIGKILL to a session's `salsa encode`: within 5 s the edge logs `the session's display
#   restarts` with process=encode, its old `salsa frame` is reaped, its adapter runs on, a new
#   `salsa frame` and `salsa encode` run, and the dev stats count the restart and new access units.
# - The same for another session's `salsa frame`, with process=frame.
# - Both clients stay open to the end of their hold and close client_closed, their V streams
#   valid throughout (a new VideoConfig and key frame after the restart, its numbers increasing):
#   at least two key frames each. Their recordings verify complete.
# - A new desktop session then opens and draws.
# A display that keeps failing still ends its session display_failed: cgroups.sh's OOM.
set -euo pipefail
source "$REPO_ROOT/checks/25-v-gateway-h264/lib.sh"
trap cleanup25 EXIT

vnc_start A
video_toml dev-vnc "$A_PORT" >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"

restarted() { # NAME ROLE: kill -9 NAME's ROLE (frame or encode); the session restarts it
  local name=$1 r=$2 sid_var="${1}_SID" pid_var other_var adapter_var frame encode
  sid=${!sid_var}
  pid_var="${name}_$(tr '[:lower:]' '[:upper:]' <<<"$r")"
  if [[ $r == frame ]]; then other_var="${name}_ENCODE"; else other_var="${name}_FRAME"; fi
  adapter_var="${name}_PID"
  kill -KILL "${!pid_var}"
  wait_for 5 log_has "the session's display restarts" "$(regex_quote "$sid")" "process=\"?$r\"?( |\$)" ||
    fail "$name: no \"the session's display restarts\" line for $sid with process=$r"
  gone_within 5000 "${!other_var}" || fail "$name: the display's other process outlived the restart by 5 s"
  alive "${!adapter_var}" || fail "$name: the session's adapter didn't outlive its $r's death"
  renewed() {
    frame=$(display_of frame "$sid") && encode=$(display_of encode "$sid") &&
      [[ $frame != "${!pid_var}" && $encode != "${!pid_var}" ]]
  }
  wait_for 5 renewed || fail "$name: no new salsa frame and salsa encode 5 s after its $r was killed"
  flowing() {
    dev_stats "$sid" "$W/r$name.json" &&
      jq -e '.video.restart.restarts == 1 and .video.encode.frames > 0' "$W/r$name.json" >/dev/null
  }
  wait_for 5 flowing ||
    fail "$name: no access unit after the restart: $(jq -c '{restart: .video.restart, encode: .video.encode}' "$W/r$name.json" | head -c 600)"
}

hold_desktop E dev-vnc 6000 --egress v
display_pids E
hold_desktop F dev-vnc 6000 --egress v
display_pids F
restarted E encode
restarted F frame

for name in E F; do
  probe_done "$name" 15 || fail "$name: the probe didn't end after its hold"
  jq -e '.error == null and .closed == "client_closed" and .keyframes >= 2' "$W/$name.json" >/dev/null ||
    fail "$name: the client's outcome is $(head -c 600 "$W/$name.json") $(tail -c 300 "$W/$name.err"), want closed client_closed with 2 key frames or more"
done

# Its recording ended cleanly: the adapter was told to stop.
complete() {
  cli verify recording verify "$F_SID" --json --state-dir "$SALSA_STATE"
  [[ $RC == 0 ]] && jq -e '.ok == true and .state == "complete"' "$W/verify.out" >/dev/null
}
wait_for 10 complete || fail "the restarted session's recording isn't complete: $(cat "$W/verify.out") $(cat "$W/verify.err")"

desktop after dev-vnc --egress v
[[ $RC == 0 ]] || fail "after: the probe exited $RC: $(tail -c 400 "$W/after.err")"
jq -e '.frames >= 1 and .keyframes >= 1 and .closed == "client_closed"' "$W/after.json" >/dev/null ||
  fail "a new desktop session after the restarts: $(cat "$W/after.json")"
echo ok
