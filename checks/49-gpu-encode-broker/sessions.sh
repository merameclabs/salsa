#!/usr/bin/env bash
# Gate 49: which desktops the broker encodes, and what happens when it
# dies, with the software stand-in and `[gpu] sessions = 2`, in --dev, on two 1024x768 vnc testenvs.
# 1. An agent's desktop (MCP session_open) gets its own `salsa encode`, with the broker empty: no
#    `display attached` line for it, and its stats say encoder kind process, backend openh264, color
#    bt709-full.
# 2. Two people's desktops attach to the broker; a third gets its own `salsa encode`, with `gpu
#    broker full (2 of 2); session S gets its own salsa encode`. All three get V.
# 3. SIGKILL to the broker: the two attached desktops go on, each
#    restarted on a `salsa encode` of its own (`the session's display restarts`, process=encode)
#    and making access units again within 5 s; the third goes on getting V; the log says `gpu
#    broker exited …; desktops encode in software until it is started again` and `gpu broker
#    starts again in 1s`, and a new `salsa broker` is ready within 5 s; a new person's desktop
#    attaches to it.
set -euo pipefail
source "$REPO_ROOT/checks/49-gpu-encode-broker/lib.sh"
trap cleanup49 EXIT

vnc_start A --size 1024x768
vnc_start Z --size 1024x768
CFG=$W/salsa.toml
{
  printf '[gpu]\nbackend = "software"\nsessions = 2\n\n'
  video_toml dev-vnc "$A_PORT"
  video_toml dev-vnc2 "$Z_PORT"
} >"$CFG"
desk_env "$(cat "$CFG")"
B=$(broker_pid)

# --- 1. An agent's desktop keeps its own salsa encode ----------------------------------------------
call ag session_open '{"target":"dev-vnc2","open_key":"gpu-agent"}'
H=$(jq -er .sc.handle "$W/ag.json") || fail "session_open gave no handle: $(head -c 400 "$W/ag.json")"
AG=$(sid_of "$H")
wait_for 5 encode_of "$AG" || fail "the agent's desktop $AG has no 'salsa encode' of its own"
! log_has 'display attached' "$(regex_quote "$AG")" || fail "the agent's desktop $AG was attached to the broker"
stats_at ag1 "$AG"
enc ag1 '.encoder.kind == "process" and .encoder.backend == "openh264" and .color == "bt709-full"' ||
  fail "the agent's desktop's encoder stats: $(jq -c .video.encode "$W/ag1.json" | head -c 600)"
echo "ok: an agent's desktop keeps its own salsa encode"

# --- 2. Two people's desktops on the broker, the third on its own salsa encode ---------------------
hold_desktop D1 dev-vnc 120000 --egress v
wait_for 5 log_has 'display attached' "$(regex_quote "$D1_SID")" 'process="?broker"?( |$)' ||
  fail "D1 ($D1_SID) wasn't attached to the broker"
hold_desktop D2 dev-vnc2 120000 --egress v
wait_for 5 log_has 'display attached' "$(regex_quote "$D2_SID")" 'process="?broker"?( |$)' ||
  fail "D2 ($D2_SID) wasn't attached to the broker"
hold_desktop D3 dev-vnc 120000 --egress v
wait_for 5 log_has 'gpu broker full \(2 of 2\)' "$(regex_quote "$D3_SID")" 'its own salsa encode' ||
  fail "no 'gpu broker full (2 of 2); session $D3_SID gets its own salsa encode' line"
wait_for 5 encode_of "$D3_SID" || fail "D3 ($D3_SID) has no 'salsa encode' of its own"
for n in D1 D2 D3; do
  sid_var="${n}_SID"
  # The stats go to sNAME.json: NAME.json is the probe's own output (hold_desktop).
  flowing() { stats_at "s$1" "$2" && enc "s$1" '.frames > 0'; }
  wait_for 10 flowing "$n" "${!sid_var}" || fail "$n got no access unit: $(jq -c .video.encode "$W/s$n.json" | head -c 600)"
done
enc sD1 ".encoder.kind == \"broker\" and .pid == $B and .broker.sessions == 2" ||
  fail "D1's encoder stats: $(jq -c .video.encode "$W/sD1.json" | head -c 600)"
enc sD3 '.encoder.kind == "process" and .color == "bt709-full"' ||
  fail "D3's encoder stats: $(jq -c .video.encode "$W/sD3.json" | head -c 600)"
echo "ok: two people's desktops on the broker; the third, over [gpu] sessions, on its own salsa encode"

# --- 3. The broker dies, and is started again -----------------------------------------------------
before=$(jq -r .video.encode.frames "$W/sD3.json")
kill -KILL "$B"
wait_for 5 log_has 'gpu broker exited' 'desktops encode in software until it is started again' ||
  fail "no 'gpu broker exited …; desktops encode in software until it is started again' line"
# Each of its desktops restarts on a salsa encode of its own, and its probe goes on.
moved() { # NAME SID PROBE
  wait_for 5 log_has "the session's display restarts" "$(regex_quote "$2")" 'process="?encode"?( |$)' ||
    fail "$1 ($2): no \"the session's display restarts\" line with process=encode"
  wait_for 5 encode_of "$2" || fail "$1 ($2) has no 'salsa encode' of its own after the broker died"
  restarted() {
    stats_at "r$1" "$2" &&
      jq -e '.video.restart.restarts == 1 and .video.encode.encoder.kind == "process" and .video.encode.frames > 0' \
        "$W/r$1.json" >/dev/null
  }
  wait_for 5 restarted "$1" "$2" ||
    fail "$1 made no access unit on its own salsa encode: $(jq -c '{restart: .video.restart, encode: .video.encode}' "$W/r$1.json" | head -c 600)"
  alive "$3" || fail "$1's probe ended when the broker died: $(head -c 400 "$W/$1.json")"
}
moved D1 "$D1_SID" "$D1_PROBE"
moved D2 "$D2_SID" "$D2_PROBE"
alive "$D3_PROBE" || fail "D3's probe ended when the broker died: $(head -c 400 "$W/D3.json")"
# Keys go to the window under the pointer: there is no window manager.
x11 A xdotool mousemove 500 400
x11 A xdotool type --delay 20 'echo still-going'
more() { stats_at D3b "$D3_SID" && jq -e --argjson b "$before" '.video.encode.frames > $b' "$W/D3b.json" >/dev/null; }
wait_for 10 more || fail "D3 made no access unit after the broker died"
# The broker is started again, and a new person's desktop attaches to it.
wait_for 5 log_has 'gpu broker starts again in 1s' || fail "no 'gpu broker starts again in 1s' line"
ready_again() { (($(log_count 'gpu broker ready') >= 2)); }
wait_for 5 ready_again ||
  fail "the broker wasn't ready again within 5 s: $(grep -E 'gpu broker' "$SALSA_STATE/stderr" | tail -n 5)"
B2=$(broker_pid)
[[ $B2 != "$B" ]] || fail "the broker's pid is still $B"
hold_desktop D4 dev-vnc2 8000 --egress v
wait_for 5 log_has 'display attached' "$(regex_quote "$D4_SID")" 'process="?broker"?( |$)' ||
  fail "D4 ($D4_SID), opened after the broker was started again, wasn't attached to it"
echo ok
