#!/usr/bin/env bash
# Gate 51's demo, for trying it by hand: kill -9 of a process of salsa serve's tree, and the
# clean start after it. In the dev shell, after `cargo build --release`:
#
#   bash checks/51-m1-hardening-fuzzing-kill-9/demo.sh
#
# It starts gate 01's test sshd and a 1024x768 vnc testenv, then the release `salsa serve --dev
# --listen 127.0.0.1:8451` on a state directory of its own with the targets dev-ssh and dev-vnc, and
# prints `ready url=https://127.0.0.1:8451 state=S` and its commands. Then it reads commands, one a
# line:
#   kill edge|keys|dialer|serve   SIGKILL to that process; prints serve's line for it (`the edge
#                                 exited`, …; none for serve) and `salsa serve exited N`, starts
#                                 serve again on the same address and state directory, and prints
#                                 `restarted in N ms`
#   check                         waits (at most 15 s) until every whole segment is anchored, then
#                                 prints one line per session in the audit log (`session ID KIND
#                                 OWNER open`, or `… closed REASON`), one per recording (`recording ID
#                                 ok STATE anchored N of M segments`), and `salsa anchor verify`'s
#                                 and `salsa audit verify`'s lines
#   quit                          stops serve and the testenvs, and exits 0
set -euo pipefail
REPO_ROOT=${REPO_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)}
export REPO_ROOT
export SALSA_BIN=${SALSA_BIN:-$REPO_ROOT/target/release/salsa}
export SALSA_DEV_BIN=${SALSA_DEV_BIN:-$REPO_ROOT/target/release/salsa-dev}
# shellcheck source=../24-vnc-desktop/lib.sh
source "$REPO_ROOT/checks/24-vnc-desktop/lib.sh"
trap 'stop_serve; target_kill; cleanup24' EXIT

LISTEN=127.0.0.1:8451
STATE=$W/state
mkdir -m 700 "$STATE"
[[ -x $SALSA_BIN && -x $DEV ]] || fail "build first: cargo build --release -p salsa -p salsa-dev"

sshd_start
TARGET_HOME=$SSHD_DIR/home
vnc_start A --size 1024x768
{
  target_toml dev-ssh "$SSHD_PORT" "$SSHD_HOSTKEY"
  vnc_toml dev-vnc "$A_PORT"
} >"$W/salsa.toml"

SERVE_PID=""
RUN=0
# Starts salsa serve on STATE and LISTEN; waits up to 10 s for its startup line.
start_serve() {
  local i line=""
  RUN=$((RUN + 1))
  OUT=$W/serve-$RUN.out
  ERR=$W/serve-$RUN.err
  : >"$OUT"
  : >"$ERR"
  "$SALSA_BIN" serve --dev --listen "$LISTEN" --state-dir "$STATE" --config "$W/salsa.toml" \
    >"$OUT" 2>"$ERR" &
  SERVE_PID=$!
  for ((i = 0; i < 1000; i++)); do
    line=$(jq -cR 'fromjson? | select(.event? == "listening")' "$OUT" 2>/dev/null | head -n 1)
    [[ -n $line ]] && break
    alive "$SERVE_PID" || fail "salsa serve exited before listening: $(tail -n 20 "$ERR")"
    sleep 0.01
  done
  [[ -n $line ]] || fail "salsa serve printed no startup line within 10 s: $(tail -n 20 "$ERR")"
  sshd_trust "$STATE"
}

stop_serve() {
  [[ -n $SERVE_PID ]] || return 0
  kill -TERM "$SERVE_PID" 2>/dev/null || true
  wait "$SERVE_PID" 2>/dev/null || true
  SERVE_PID=""
}

kill_one() { # edge|keys|dialer|serve
  local what=$1 victim t0 rc=0 line
  case $what in
    serve) victim=$SERVE_PID ;;
    edge | keys | dialer)
      victim=$(SALSA_PID=$SERVE_PID tree_role "$what" | head -n 1)
      [[ -n $victim ]] || {
        echo "salsa serve has no $what child"
        return 0
      }
      ;;
    *)
      echo "kill what? edge, keys, dialer or serve"
      return 0
      ;;
  esac
  kill -KILL "$victim"
  wait "$SERVE_PID" || rc=$?
  SERVE_PID=""
  if [[ $what != serve ]]; then
    [[ $what == keys ]] && what="keys process"
    line=$(grep -F "the $what exited" "$ERR" | tail -n 1 || true)
    [[ -n $line ]] || line="no line 'the $what exited' in the log"
    echo "$line"
  fi
  echo "salsa serve exited $rc"
  t0=$(stamp)
  start_serve
  echo "restarted in $(ms_since "$t0") ms"
}

check() {
  local ids id i
  ids=$("$SALSA_BIN" recording list --json --state-dir "$STATE" | jq -r '.recordings[].id')
  # Every whole segment anchored, waiting at most 15 s.
  for ((i = 0; i < 150; i++)); do
    local all=1
    for id in $ids; do
      "$SALSA_BIN" recording verify "$id" --json --state-dir "$STATE" >"$W/rec-$id.json" 2>/dev/null || true
      jq -e '.anchored_segments == .segments' "$W/rec-$id.json" >/dev/null 2>&1 || all=0
    done
    ((all == 1)) && break
    sleep 0.1
  done
  "$SALSA_BIN" audit list --limit 0 --json --state-dir "$STATE" >"$W/audit.json"
  jq -r '[.entries[] | select(.action == "session.opened" or .action == "session.closed")] |
    group_by(.subject) | sort_by(.[0].seq)[] |
    (map(select(.action == "session.opened"))[0]) as $o |
    (map(select(.action == "session.closed"))[0]) as $c |
    "session \($o.subject) \($o.detail.kind) \($o.actor) " +
      (if $c then "closed \($c.detail.reason)" else "open" end)' "$W/audit.json"
  for id in $ids; do
    jq -r '"recording \(.id) \(if .ok then "ok" else "FAILED" end) \(.state) anchored \(.anchored_segments) of \(.segments) segments" +
      (if .error then " (\(.error))" else "" end)' "$W/rec-$id.json"
  done
  "$SALSA_BIN" anchor verify --state-dir "$STATE" 2>&1 || true
  "$SALSA_BIN" audit verify --state-dir "$STATE" 2>&1 || true
}

start_serve
echo "ready url=https://$LISTEN state=$STATE"
echo "commands: kill edge|keys|dialer|serve · check · quit"
while IFS= read -r -p '> ' cmd; do
  case $cmd in
    "kill "*) kill_one "${cmd#kill }" ;;
    check) check ;;
    quit) break ;;
    "") ;;
    *) echo "commands: kill edge|keys|dialer|serve · check · quit" ;;
  esac
done
echo "stopping"
