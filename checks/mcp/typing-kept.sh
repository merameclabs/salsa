#!/usr/bin/env bash
# shellcheck disable=SC2016  # jq filters, with jq's own $variables, in single quotes
# What a person typed into a tty job stays withheld, black-box, in --dev on dev-ssh, as --dev's
# agent over MCP in run r1 and the person's watcher (`salsa-dev probe watch`) with the page API's
# lease ops:
# - The agent's session of run r1 starts a tty bash and echoes AGENT-42 in it, then asks for a
#   person (`login`). The person takes the job over, runs `echo SECRET-$((7*11))` and hands back.
# - A second session of r1 reads the job (wait_event): AGENT-42 shows, nothing of the person's
#   command or its answer does (each byte is `*`), and the result says what it withheld
#   (`withheld`).
# - salsa serve stops and starts again on the same state: a new session of r1 reads the job the
#   same way.
set -euo pipefail
source "$REPO_ROOT/checks/31-watch-and-take-over-live/lib.sh"
trap cleanup31 EXIT

j() { jq -nc "$@"; }
watch_env ""

# Holds for the read in $W/NAME.json: the agent's own output shows, the person's doesn't, and the
# result says what it withheld.
withheld_read() { # NAME
  jq -e '.is_error == false and (.sc.head + .sc.tail | contains("AGENT-42"))
      and (.sc.withheld | length == 1 and (.[0].to > .[0].from))
      and (.sc.head + .sc.tail | contains("*****"))' \
    "$W/$1.json" >/dev/null || fail "$1: the read of $J: $(jq -c 'del(.images)' "$W/$1.json" | head -c 1500)"
  ! grep -q 'SECRET' "$W/$1.json" || fail "$1: the person's typing reached the agent: $(jq -c .sc "$W/$1.json" | head -c 1500)"
}
read_in() { # NAME OPEN_KEY LANE: a new session of r1 on LANE reads the job
  call "$1-open" session_open "$(j --arg k "$2" --arg r "r1/$3" '{target: "dev-ssh", open_key: $k, run_id: $r}')"
  local h
  h=$(jq -er .sc.handle "$W/$1-open.json")
  call "$1" wait_event "$(j --arg h "$h" --arg j "$J" --arg r "r1/$3" '{handle: $h, job: $j, run_id: $r, timeout_ms: 0}')"
}

# --- 1. The job, the request, the person's typing ---------------------------------------------
call s1 session_open '{"target":"dev-ssh","open_key":"kept-1","run_id":"r1/a"}'
H=$(jq -er .sc.handle "$W/s1.json")
call j1 shell_run "$(j --arg h "$H" '{handle: $h, run_id: "r1/a", cmd: "PS1=\"job$ \" bash --norc --noprofile -i",
  tty: true, cols: 80, rows: 24, yield_ms: 1000}')"
J=$(jq -er .sc.job "$W/j1.json")
call w0 shell_write "$(j --arg h "$H" --arg j "$J" '{handle: $h, run_id: "r1/a", job: $j, chars: "echo AGENT-$((6*7))\n", yield_ms: 1000}')"
jq -e '.is_error == false and (.sc.head + .sc.tail | contains("AGENT-42"))' "$W/w0.json" >/dev/null ||
  fail "the agent's command in the job: $(head -c 800 "$W/w0.json")"
steps "$W/t.script" \
  "{\"wait_file\": \"$W/c1.cue\", \"timeout_ms\": 60000}" \
  '{"wait_lease": {"state": "person", "role": "controller"}}' \
  '{"type": "echo SECRET-$((7*11))\r"}' \
  '{"wait": "SECRET-77", "timeout_ms": 15000}' \
  "{\"wait_file\": \"$W/c2.cue\", \"timeout_ms\": 60000}" \
  '{"wait_lease": {"state": "agent", "role": "viewer"}}' \
  '{"close": true}'
pw_bg T "$H/$J" "$W/t.script"
V=$(viewer_of T)
call r1 request_human "$(j --arg h "$H" '{handle: $h, run_id: "r1/a", kind: "login", reason: "Sign in"}')"
jq -e '.is_error == false and .sc.request.kind == "login"' "$W/r1.json" >/dev/null || fail "request_human: $(head -c 800 "$W/r1.json")"
lease t1 "$H" take_over "$V"
[[ $HTTP_STATUS == 200 ]] || fail "take_over: HTTP $HTTP_STATUS: $(cat "$W/t1.json")"
cue c1
wait_for 20 ev T 'any(.[]; .type == "Step" and .step == {"wait": "SECRET-77", "timeout_ms": 15000})' ||
  fail "the person's command didn't answer in the job: $(evs T)"
lease h1 "$H" hand_back
[[ $HTTP_STATUS == 200 ]] || fail "hand_back: HTTP $HTTP_STATUS: $(cat "$W/h1.json")"
cue c2
pw_done T 15 || fail "the watcher didn't end cleanly ($RC): $(tail -c 600 "$W/T.err")"
echo "ok: the person typed into the agent's job after its login request"

# --- 2. Another session of the run -------------------------------------------------------------
read_in p2 kept-2 b
withheld_read p2
echo "ok: another session of the run reads the job with the person's typing withheld"

# --- 3. After a restart ------------------------------------------------------------------------
salsa_stop || fail "salsa serve didn't stop cleanly"
SALSA_KEEP_STATE=1 salsa_start --config "$W/salsa.toml"
serve_env
read_in p3 kept-3 c
withheld_read p3
jq -e --slurpfile b "$W/p2.json" '.sc.withheld == $b[0].sc.withheld' "$W/p3.json" >/dev/null ||
  fail "the ranges changed across the restart: $(jq -c .sc.withheld "$W/p2.json") then $(jq -c .sc.withheld "$W/p3.json")"
echo "ok: after a restart a new session of the run reads the job with the person's typing withheld"
