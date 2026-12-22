#!/usr/bin/env bash
# Gate 09: salsa serve is a supervisor. With a terminal session and an agent session open, its
# children are exactly one edge, one dialer, two adapters and one keys process, each with --parent
# set to it and each leading its own process group. The supervisor and the edge hold the listening
# socket; the supervisor holds no other TCP socket and the dialer none; no process but the adapters
# holds a connection to the target; no process of the tree has a named UNIX socket.
set -euo pipefail
source "$REPO_ROOT/checks/09-compartments/lib.sh"
trap jobs_cleanup EXIT

jobs_env
S=$SALSA_PID
PORT=${SALSA_URL##*:}

hold_terminal T 30000
api POST /sessions '{"target":"dev-ssh"}'
expect 201
H=$(jq -r .handle "$RESP")
api POST "/sessions/$H/jobs" '{"cmd":"echo agent-ok"}'
expect 201
jq -e '.status == "exited" and .exit_code == 0 and (.head | contains("agent-ok"))' "$RESP" >/dev/null ||
  fail "the agent session's job: $(head -c 400 "$RESP")"

# The children.
mapfile -t kids < <(children "$S")
edges=() dialers=() adapters=() keys=() others=()
for k in "${kids[@]}"; do
  case $(role "$k") in
    edge) edges+=("$k") ;;
    dialer) dialers+=("$k") ;;
    adapter) adapters+=("$k") ;;
    keys) keys+=("$k") ;;
    *) others+=("$k: $(tr '\0' ' ' <"/proc/$k/cmdline" 2>/dev/null)") ;;
  esac
done
((${#edges[@]} == 1)) || fail "salsa serve has ${#edges[@]} edge children, want 1"
((${#dialers[@]} == 1)) || fail "salsa serve has ${#dialers[@]} dialer children, want 1"
((${#adapters[@]} == 2)) || fail "with two sessions open, salsa serve has ${#adapters[@]} adapter children, want 2"
((${#keys[@]} == 1)) || fail "salsa serve has ${#keys[@]} keys children, want 1"
((${#others[@]} == 0)) || fail "salsa serve has other children: ${others[*]}"
E=${edges[0]}
D=${dialers[0]}
[[ " ${adapters[*]} " == *" $T_PID "* ]] || fail "the terminal session's adapter isn't a child of salsa serve"
[[ -z $(children "$E") ]] || fail "the edge has children: $(children "$E" | paste -sd' ')"
[[ -z $(children "$D") ]] || fail "the dialer has children: $(children "$D" | paste -sd' ')"
# The keys process isn't dumpable, so its sockets can't be listed from here (gate 14's keys.process
# checks it).
[[ -z $(children "${keys[0]}") ]] || fail "the keys process has children: $(children "${keys[0]}" | paste -sd' ')"

# Each child leads its own process group and names its parent.
for k in "${kids[@]}"; do
  pg=$(stat_field "$k" 3)
  [[ $pg == "$k" ]] || fail "$(role "$k") $k is in process group $pg, not its own"
  args=" $(tr '\0' ' ' <"/proc/$k/cmdline") "
  [[ $args == *" --parent $S "* ]] || fail "$(role "$k") $k doesn't have --parent $S: $args"
done

# The listening socket: held by the supervisor and the edge only.
mapfile -t listen < <(tcp_inodes listen "$PORT")
((${#listen[@]} == 1)) || fail "want one listening socket on port $PORT, found ${#listen[@]}"
L=${listen[0]}
printf '%s\n' "$L" | holds_any "$S" || fail "the supervisor doesn't hold the listening socket"
printf '%s\n' "$L" | holds_any "$E" || fail "the edge doesn't hold the listening socket"
if printf '%s\n' "$L" | holds_any "$D"; then fail "the dialer holds the listening socket"; fi

# The supervisor holds no other TCP socket, and the dialer holds none.
if all_tcp_inodes | grep -vxF "$L" | holds_any "$S"; then
  fail "the supervisor holds a TCP socket besides the listener"
fi
if all_tcp_inodes | holds_any "$D"; then fail "the dialer holds a TCP socket"; fi

# The target legs: at least two connections to the test sshd, held by none of these three.
mapfile -t legs < <(tcp_inodes peer "$SSHD_PORT")
((${#legs[@]} >= 2)) || fail "want at least 2 connections to the test sshd, found ${#legs[@]}"
for p in "$S" "$E" "$D"; do
  if printf '%s\n' "${legs[@]}" | holds_any "$p"; then
    fail "$(role "$p") $p holds a connection to the target"
  fi
done

# No named or abstract UNIX sockets. (Adapters can't make one: seccomp kills socket and bind.)
for p in "$S" "$E" "$D"; do
  if unix_named_inodes | holds_any "$p"; then fail "$(role "$p") $p holds a named UNIX socket"; fi
done
echo ok
