#!/usr/bin/env bash
# s8.HOST: every S8 scenario for one host on the reference machine, against `salsa serve --dev`,
# gate 30's fake desktops (s8, and s8-prod tagged prod) and gate 05's sshd (dev-ssh), each through
# the tap.
#
#   hosts.sh claude-code   real Claude Code ($SALSA_CLAUDE -p) and the scripted model: smoke,
#                          images, retry, approval, revoke, timeout, parallel
#   hosts.sh ts-sdk        the MCP TypeScript SDK 1.32.2's client, through salsa mcp's 2025-11-25
#                          front: images, retry, approval (url, form, form declined), revoke,
#                          timeout
#   hosts.sh codex         real Codex (codex exec, of the pinned nixpkgs) and the scripted model:
#                          images, unasked (its own approval, with no one there), approval
#   hosts.sh HOST SCENARIO...   only those
#   hosts.sh agents-sdk    openai-agents 0.20.0's MCPServerStdio (2026-07-28): images, retry,
#                          approval, revoke, timeout
#
# Each scenario's driver runs, this script does the person's part where there is one (a kill, a
# lease change, a confirmation in the page) when the driver's cue says so, and then `s8.py judge`
# decides from the tap's log, the driver's output or the scripted model's log, and the fake
# desktops' input logs. Its results go to $S8_RUN_DIR (default $W/run), for `s8.py record`.
# Scenarios never retry: the margins in the judge are wide enough for a stalled box.
set -euo pipefail
# Outside the gate (run by hand), the repository is the one this script is in.
export REPO_ROOT=${REPO_ROOT:-$(git -C "$(dirname "$0")" rev-parse --show-toplevel)}
source "$REPO_ROOT/checks/50-m3-agent-host-matrix-and/lib.sh"
trap cleanup50 EXIT

HOST=${1:?usage: hosts.sh claude-code|codex|ts-sdk|agents-sdk [SCENARIO...]}
shift
case $HOST in
  claude-code) SCENARIOS=(smoke images retry approval revoke timeout parallel) ;;
  codex) SCENARIOS=(images unasked approval) ;;
  ts-sdk | agents-sdk) SCENARIOS=(images retry approval revoke timeout) ;;
  *) fail "unknown host $HOST" ;;
esac
# Named scenarios only (claude.sh's, or a person's re-run of one): each must be the host's.
if [[ $# -gt 0 ]]; then
  for s in "$@"; do [[ " ${SCENARIOS[*]} " == *" $s "* ]] || fail "$HOST has no scenario $s"; done
  SCENARIOS=("$@")
fi
s8_env
[[ $HOST == ts-sdk ]] && hosts_install
[[ $HOST == codex ]] && codex_find
RUN=${S8_RUN_DIR:-$W/run}
mkdir -p "$RUN"

# drive NAME SCENARIO [ARGS...]: the host's driver in the background; DRIVER is its pid. Claude
# Code's SCENARIO is the scripted model's script, and ARGS its environment (VAR=VALUE).
drive() {
  local name=$1 scenario=$2
  shift 2
  mkdir -p "$W/$name.cues"
  : >"$W/$name.tap.jsonl"
  case $HOST in
    claude-code)
      claude_start "$name" "$scenario" "$@"
      DRIVER=$CC_PID
      ;;
    codex)
      codex_start "$name" "$scenario" "$@"
      DRIVER=$CC_PID
      ;;
    ts-sdk | agents-sdk)
      local driver tap_py=()
      # The TS host runs as a copy in target/s8-hosts, so it is told where tap.py is.
      if [[ $HOST == ts-sdk ]]; then
        driver=(node "$TS_HOST")
        tap_py=(--tap-py "$C50/tap.py")
      else
        driver=(python3 -I "$C50/agents_host.py")
      fi
      "${driver[@]}" "$scenario" "${tap_py[@]}" --salsa "$SALSA_BIN" --state "$SALSA_STATE" --tap "$W/$name.tap.jsonl" \
        --cues "$W/$name.cues" "$@" >"$W/$name.out" 2>"$W/$name.err" </dev/null &
      DRIVER=$!
      PROCS50+=("$DRIVER")
      ;;
  esac
}

# done_ok NAME [SECONDS]: waits for the driver; fails unless it exited 0.
done_ok() {
  local name=$1
  wait_pid "$DRIVER" "${2:-300}" ||
    fail "$name: the $HOST driver was still running after ${2:-300} s: $(tail -c 800 "$W/$name.err")"
  ((RC == 0)) || fail "$name: the $HOST driver exited $RC: $(tail -c 1200 "$W/$name.err")"
}

judge() { # SCENARIO NAME [ARGS...]
  local scenario=$1 name=$2
  shift 2
  s8py judge "$HOST" "$scenario" --dir "$W" --name "$name" --results "$RUN" --s8 "$S8_EVENTS" \
    --s8-prod "$S8_PROD_EVENTS" "$@" || fail "$HOST $scenario ($name): the judge failed (above)"
}

# The pending approval's id, once approval_list (GET /api/v1/me/approvals) lists one (up to 60 s).
pending_approval() {
  local i id=""
  for ((i = 0; i < 600; i++)); do
    page GET /api/v1/me/approvals
    if [[ $HTTP_STATUS == 200 ]]; then
      id=$(jq -r '.items[0].id // empty' "$RESP")
      [[ -n $id ]] && break
    fi
    sleep 0.1
  done
  [[ -n $id ]] || fail "no approval was pending within 60 s"
  echo "$id"
}

confirm_in_page() { # ID: approval_decide, as --dev's browser
  page POST "/api/v1/me/approvals/$1" '{"decision": "confirm"}'
  [[ $HTTP_STATUS == 200 ]] || fail "confirm $1: HTTP $HTTP_STATUS: $(head -c 300 "$RESP")"
}

# The person's part of a kill: dev is killed while the driver loops, and lifted when it asks.
kill_side() { # NAME
  local c=$W/$1.cues
  cue_wait "$c" looping
  sleep 1
  "$SALSA_BIN" agent kill dev --reason "S8's revoke scenario" --wait-ms 5000 --state-dir "$SALSA_STATE" \
    >"$W/$1.kill.out" 2>&1 || fail "salsa agent kill dev: $(tail -c 400 "$W/$1.kill.out")"
  KILL_WALL=$(date +%s.%N) # wall clock: s8.py orders it among the hosts' wall_sent, on the same clock
  KILL_MARK=$(fake_mark "$S8_EVENTS")
  cue_wait "$c" lift 180
  "$SALSA_BIN" agent lift dev --state-dir "$SALSA_STATE" >"$W/$1.lift.out" 2>&1 ||
    fail "salsa agent lift dev: $(tail -c 400 "$W/$1.lift.out")"
  LIFT_MARK=$(fake_mark "$S8_EVENTS")
  cue_go "$c" lift
}

# The person's part of a lease change: a watcher attaches; pause, take_over by it, hand_back.
lease_side() { # NAME
  local c=$W/$1.cues h v wname=${1//-/_}_w
  cue_wait "$c" pause
  h=$(cat "$c/pause.reached")
  steps "$W/$1.watch" '{"wait_lease": {"state": "agent", "role": "viewer"}}' \
    "{\"wait_file\": \"$W/$wname.cue\", \"timeout_ms\": 180000}"
  pw_bg "$wname" "$h" "$W/$1.watch"
  v=$(viewer_of "$wname")
  PAUSE_MARK=$(fake_mark "$S8_EVENTS")
  lease "$1-pause" "$h" pause
  [[ $HTTP_STATUS == 200 ]] || fail "pause: HTTP $HTTP_STATUS: $(head -c 300 "$W/$1-pause.json")"
  cue_go "$c" pause
  cue_wait "$c" take_over
  lease "$1-take" "$h" take_over "$v"
  [[ $HTTP_STATUS == 200 ]] || fail "take_over: HTTP $HTTP_STATUS: $(head -c 300 "$W/$1-take.json")"
  cue_go "$c" take_over
  cue_wait "$c" hand_back
  lease "$1-back" "$h" hand_back
  [[ $HTTP_STATUS == 200 ]] || fail "hand_back: HTTP $HTTP_STATUS: $(head -c 300 "$W/$1-back.json")"
  BACK_MARK=$(fake_mark "$S8_EVENTS")
  cue_go "$c" hand_back
  LEASE_WATCHER=$wname
}

scenario_smoke() {
  drive smoke smoke
  done_ok smoke
  judge smoke smoke
}

scenario_images() {
  drive images images
  done_ok images
  judge images images
}

# Codex as `codex mcp add` leaves it, with no one to ask: it refuses an act by itself.
scenario_unasked() {
  local mark
  mark=$(fake_mark "$S8_PROD_EVENTS")
  drive unasked approval
  done_ok unasked
  judge unasked unasked --mark "held=$mark"
}

scenario_retry() {
  local mark
  mark=$(fake_mark "$S8_EVENTS")
  rm -f "$TARGET_HOME/retry.txt"
  if [[ $HOST == claude-code ]]; then
    drive retry retry MCP_TOOL_TIMEOUT=1500
  else
    drive retry retry
  fi
  done_ok retry
  judge retry retry --mark "from=$mark" --home "$TARGET_HOME"
}

scenario_approval() {
  local mark confirm ap name
  if [[ $HOST == ts-sdk ]]; then
    for mode in url form decline; do
      name=approval-$mode
      mark=$(fake_mark "$S8_PROD_EVENTS")
      case $mode in
        url) drive "$name" approval --elicit url ;;
        form) drive "$name" approval --elicit form ;;
        decline) drive "$name" approval --elicit form --decline ;;
      esac
      confirm=""
      if [[ $mode == url ]]; then
        ap=$(pending_approval)
        sleep 1 # the front's loop resends the state while it is pending
        confirm=$(fake_mark "$S8_PROD_EVENTS")
        confirm_in_page "$ap"
      fi
      done_ok "$name"
      judge approval "$name" --mode "$mode" --mark "held=$mark" ${confirm:+--mark "confirm=$confirm"}
    done
    return
  fi
  mark=$(fake_mark "$S8_PROD_EVENTS")
  if [[ $HOST == codex ]]; then
    drive approval approval 'default_tools_approval_mode = "approve"'
  else
    drive approval approval
  fi
  if [[ $HOST == agents-sdk ]]; then
    cue_wait "$W/approval.cues" held
    ap=$(cat "$W/approval.cues/held.reached")
    [[ -n $ap ]] || ap=$(pending_approval)
  else
    ap=$(pending_approval)
  fi
  confirm=$(fake_mark "$S8_PROD_EVENTS")
  confirm_in_page "$ap"
  [[ $HOST == agents-sdk ]] && cue_go "$W/approval.cues" held
  done_ok approval
  judge approval approval --mark "held=$mark" --mark "confirm=$confirm"
}

scenario_revoke() {
  local mark
  if [[ $HOST == claude-code ]]; then
    mark=$(fake_mark "$S8_EVENTS")
    drive revoke-kill revoke-kill
    kill_side revoke-kill
    done_ok revoke-kill
    judge revoke-kill revoke-kill --mark "from=$mark" --mark "kill=$KILL_MARK" --mark "lift=$LIFT_MARK" \
      --mark "kill_wall=$KILL_WALL"
    mark=$(fake_mark "$S8_EVENTS")
    drive revoke-lease revoke-lease
    lease_side revoke-lease
    done_ok revoke-lease
    cue "$LEASE_WATCHER"
    judge revoke-lease revoke-lease --mark "from=$mark" --mark "pause=$PAUSE_MARK" --mark "back=$BACK_MARK"
    return
  fi
  mark=$(fake_mark "$S8_EVENTS")
  drive revoke revoke
  kill_side revoke
  lease_side revoke
  done_ok revoke
  cue "$LEASE_WATCHER"
  judge revoke-kill revoke --mark "from=$mark" --mark "kill=$KILL_MARK" --mark "lift=$LIFT_MARK" \
    --mark "until=$PAUSE_MARK" --mark "kill_wall=$KILL_WALL"
  judge revoke-lease revoke --mark "from=$LIFT_MARK" --mark "pause=$PAUSE_MARK" --mark "back=$BACK_MARK"
}

scenario_timeout() {
  drive timeout timeout
  done_ok timeout 200
  judge timeout timeout
}

scenario_parallel() {
  local mark
  mark=$(fake_mark "$S8_EVENTS")
  drive parallel parallel
  done_ok parallel
  judge parallel parallel --mark "from=$mark"
}

for s in "${SCENARIOS[@]}"; do
  "scenario_$s"
  echo "ok: $HOST $s"
done
echo "ok: s8.$HOST: ${SCENARIOS[*]}"
