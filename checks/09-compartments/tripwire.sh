#!/usr/bin/env bash
# Gate 09: the seccomp tripwires. For each of connect, socket, exec, ptrace and unshare, a dev
# probe makes a fresh terminal session's adapter try it: the probe answers 503, the adapter is
# gone within 2 s, the log says `adapter killed by seccomp` with its session, and the client got
# Closed with adapter_failed. A local listener never sees a connection, and an agent session
# opened before them, and a new terminal session, still work.
set -euo pipefail
source "$REPO_ROOT/checks/09-compartments/lib.sh"
LISTENER=""
stop_listener() { if [[ -n $LISTENER ]]; then kill "$LISTENER" 2>/dev/null || true; fi; }
trap 'stop_listener; jobs_cleanup' EXIT

dead() { ! alive "$1"; }

jobs_env

# A listener that records every connection it accepts.
: >"$W/accepted"
python3 -I -c '
import socket, sys
s = socket.socket()
s.bind(("127.0.0.1", 0))
s.listen(16)
print(s.getsockname()[1], flush=True)
while True:
    c, peer = s.accept()
    with open(sys.argv[1], "a") as f:
        f.write(f"{peer}\n")
    c.close()
' "$W/accepted" >"$W/listener.port" &
LISTENER=$!
wait_for 5 test -s "$W/listener.port" || fail "the listener didn't start"
P=$(cat "$W/listener.port")

api POST /sessions '{"target":"dev-ssh"}'
expect 201
F=$(jq -r .handle "$RESP")
api POST "/sessions/$F/jobs" '{"cmd":"echo before"}'
expect 201

for op in connect socket exec ptrace unshare; do
  hold_terminal X 30000
  case $op in
    connect | socket) body=$(probe_body "op=$op" "port=$P") ;;
    exec) body=$(probe_body op=exec path=/bin/sh) ;;
    ptrace) body=$(probe_body op=ptrace "pid=$SALSA_PID") ;;
    unshare) body=$(probe_body op=unshare) ;;
  esac
  dev_probe "$X_SID" "$body"
  [[ $HTTP_STATUS == 503 ]] || fail "$op: the probe answered HTTP $HTTP_STATUS ($(head -c 300 "$RESP")); want 503, a dead adapter"
  gone_within 2000 "$X_PID" || fail "$op: the adapter $X_PID was still running 2 s after the probe"
  wait_for 3 log_has 'adapter killed by seccomp' "$X_SID" ||
    fail "$op: no 'adapter killed by seccomp' log line for $X_SID"
  wait_for 10 dead "$X_PROBE" || fail "$op: the terminal client didn't end"
  wait "$X_PROBE" 2>/dev/null || true
  [[ -f $X_DIR/events.jsonl ]] || fail "$op: the terminal client wrote no events.jsonl: $(tail -c 400 "$X_DIR/probe.err")"
  reason=$(jq -rs 'map(select(.type == "Closed")) | .[0].reason // "none"' "$X_DIR/events.jsonl")
  [[ $reason == adapter_failed ]] || fail "$op: the client's Closed reason is $reason, want adapter_failed"
done

[[ ! -s $W/accepted ]] || fail "the listener accepted connections from an adapter: $(cat "$W/accepted")"
api POST "/sessions/$F/jobs" '{"cmd":"echo after"}'
expect 201
jq -e '.head | contains("after")' "$RESP" >/dev/null || fail "the agent session stopped working"
"$DEV" probe term --url "$SALSA_SWP" --insecure --target dev-ssh --open-then-close ||
  fail "a new terminal session didn't work after the tripwires"
alive "$SALSA_PID" || fail "salsa serve died"
[[ -n $(tree_role edge) && -n $(tree_role dialer) ]] || fail "the edge or the dialer died"
echo ok
