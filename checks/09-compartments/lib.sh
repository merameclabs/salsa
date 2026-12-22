# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 09 helpers, on top of gate 05's (the test sshd, salsa serve, the agent API through curl,
# `adapters`, `wait_for`, `stat_field`): salsa serve's process tree, terminal sessions held open
# in the background, sockets in /proc, the dev probe, and the log.
#
#   children PID              PID's direct children, one per line
#   role PID                  what PID runs: serve, edge, dialer, adapter, keys, frame or
#                             encode, agent-run (an agent run's runner), or other
#   tree_role ROLE            salsa serve's ($SALSA_PID) children running ROLE, one per line
#   session_of PID            the --session of an adapter
#   adapter_of SESSION        the pid of salsa serve's adapter child with --session SESSION
#   hold_terminal NAME [MS]   opens a terminal session on $HOLD_TARGET (default dev-ssh) with
#                             `salsa-dev probe term --script`, which waits for the prompt, sleeps
#                             MS ms (default 30000), then sends Close; it runs in the background.
#                             Sets NAME_SID (the session id), NAME_PID (its adapter), NAME_PROBE
#                             (the probe's pid) and NAME_DIR (its --out directory)
#   term_probe_bg NAME SECS STEP...   hold_terminal with these JSON steps (each one line), waiting
#                             up to SECS s for the session to open
#   status_of PID FIELD       a field of /proc/PID/status, without its name
#   socket_inodes PID         the socket inodes PID's fds point at (needs read access to its fds)
#   tcp_inodes MODE PORT      TCP socket inodes from /proc/net/tcp and tcp6: MODE listen (local
#                             port PORT, LISTEN) or peer (remote port PORT, ESTABLISHED)
#   all_tcp_inodes            every TCP socket inode
#   unix_named_inodes         inodes of UNIX sockets with a path or an abstract name
#   holds_any PID             true if PID holds a socket whose inode is on stdin
#   dev_probe SESSION BODY    POST /api/dev/sessions/SESSION/probe with fresh auth headers
#                             (gate 05's auth_headers); the body goes to $RESP and the
#                             status to HTTP_STATUS. AUTH and ORIGIN work as they do for `api`
#   probe_body KEY=VALUE...   a compact JSON object: numbers stay numbers, the rest are strings
#   gone_within MS PID...     true once every PID is gone (zombies count as gone)
#   log_has REGEX...          true if one line of salsa serve's stderr matches every regex
#                             (Python syntax); LOG_FILE overrides the file
#   regex_quote TEXT          TEXT as a regex that matches it literally
source "$REPO_ROOT/checks/05-shell-jobs/lib.sh"

children() { # PID
  cat /proc/"$1"/task/*/children 2>/dev/null | tr ' ' '\n' | grep -v '^$' || true
}

role() { # PID
  local -a argv=()
  mapfile -d '' -t argv <"/proc/$1/cmdline" 2>/dev/null || true
  if [[ ${argv[0]:-} != salsa && ${argv[0]:-} != */salsa ]]; then
    echo other
    return 0
  fi
  case ${argv[1]:-} in
    serve | edge | dialer | adapter | keys | frame | encode | agent-run) echo "${argv[1]}" ;;
    *) echo other ;;
  esac
}

tree_role() { # ROLE
  local p
  for p in $(children "$SALSA_PID"); do
    if [[ $(role "$p") == "$1" ]]; then echo "$p"; fi
  done
  return 0
}

session_of() { # PID
  local -a argv=()
  local i
  mapfile -d '' -t argv <"/proc/$1/cmdline" 2>/dev/null || true
  for ((i = 0; i + 1 < ${#argv[@]}; i++)); do
    if [[ ${argv[i]} == --session ]]; then
      echo "${argv[i + 1]}"
      return 0
    fi
  done
  return 1
}

adapter_of() { # SESSION
  local p
  for p in $(children "$SALSA_PID"); do
    if [[ $(role "$p") == adapter && $(session_of "$p") == "$1" ]]; then
      echo "$p"
      return 0
    fi
  done
  return 1
}

hold_terminal() { # NAME [MS]
  term_probe_bg "$1" 10 '{"wait_prompt": true}' "{\"sleep_ms\": ${2:-30000}}"
}

term_probe_bg() { # NAME SECS STEP...
  local name=$1 secs=$2 dir i sid="" pid=""
  shift 2
  dir=$(mktemp -d "$W/term-$name.XXXXXX")
  printf '%s\n' "$@" >"$dir/script.jsonl"
  "$DEV" probe term --url "$SALSA_SWP" --insecure --target "${HOLD_TARGET:-dev-ssh}" \
    --script "$dir/script.jsonl" --out "$dir" >"$dir/probe.out" 2>"$dir/probe.err" &
  printf -v "${name}_PROBE" '%s' "$!"
  printf -v "${name}_DIR" '%s' "$dir"
  for ((i = 0; i < secs * 100; i++)); do
    sid=$(jq -er .session_id "$dir/session.json" 2>/dev/null) && break
    sid=""
    sleep 0.01
  done
  [[ -n $sid ]] || fail "terminal session $name didn't open: $(tail -c 600 "$dir/probe.err")"
  printf -v "${name}_SID" '%s' "$sid"
  for ((i = 0; i < 500; i++)); do # its adapter, up to 5 s
    pid=$(adapter_of "$sid") && break
    pid=""
    sleep 0.01
  done
  [[ -n $pid ]] || fail "session $sid has no adapter child of salsa serve"
  printf -v "${name}_PID" '%s' "$pid"
}

status_of() { # PID FIELD
  awk -v f="$2:" '$1 == f { $1 = ""; sub(/^ +/, ""); print; exit }' "/proc/$1/status"
}

socket_inodes() { # PID
  local f l
  for f in /proc/"$1"/fd/*; do
    l=$(readlink "$f" 2>/dev/null) || continue
    if [[ $l == socket:\[*\] ]]; then
      l=${l#socket:[}
      echo "${l%]}"
    fi
  done
  return 0
}

tcp_inodes() { # listen|peer PORT
  local hex
  hex=$(printf '%04X' "$2")
  awk -v mode="$1" -v port="$hex" 'FNR > 1 {
      split($2, l, ":"); split($3, r, ":")
      if (mode == "listen" && $4 == "0A" && l[2] == port) print $10
      if (mode == "peer" && $4 == "01" && r[2] == port) print $10
    }' /proc/net/tcp /proc/net/tcp6 2>/dev/null
}

all_tcp_inodes() { awk 'FNR > 1 { print $10 }' /proc/net/tcp /proc/net/tcp6 2>/dev/null; }

unix_named_inodes() { awk 'NR > 1 && NF >= 8 { print $7 }' /proc/net/unix; }

# True if PID's fds include one of the inodes on stdin. All of stdin is read first, so the writer
# never sees SIGPIPE.
holds_any() { # PID
  local want mine
  want=$(cat)
  mine=$(socket_inodes "$1")
  [[ -n $want && -n $mine ]] || return 1
  grep -qxF -f <(printf '%s\n' "$want") <<<"$mine"
}

dev_probe() { # SESSION BODY
  local args=(-sS -k -o "$RESP" -w '%{http_code}' -X POST)
  LAST="probe $2 on $1"
  case ${AUTH:-token} in
    token)
      auth_headers POST "$SALSA_URL/api/dev/sessions/$1/probe"
      args+=(-H "@$W/auth.h")
      ;;
    none) ;;
    *) args+=(-H "Authorization: $AUTH") ;;
  esac
  if [[ -n ${ORIGIN:-} ]]; then args+=(-H "Origin: $ORIGIN"); fi
  args+=(-H 'Content-Type: application/json' --data-binary "$2")
  HTTP_STATUS=$(curl "${args[@]}" "$SALSA_URL/api/dev/sessions/$1/probe") || fail "curl $LAST failed"
}

probe_body() { # KEY=VALUE...
  python3 -I -c '
import json, sys
body = {}
for kv in sys.argv[1:]:
    k, v = kv.split("=", 1)
    body[k] = int(v) if v.isdigit() else v
print(json.dumps(body, separators=(",", ":")))' "$@"
}

gone_within() { # MS PID...
  local ms=$1 t0 p any
  shift
  t0=$(mono_ms)
  while :; do
    any=0
    for p in "$@"; do
      if alive "$p"; then any=1; fi
    done
    ((any == 0)) && return 0
    (($(mono_since "$t0") < ms)) || return 1
    sleep 0.02
  done
}

log_has() { # REGEX...
  python3 -I - "${LOG_FILE:-$SALSA_STATE/stderr}" "$@" <<'PY'
import re
import sys

pats = [re.compile(p) for p in sys.argv[2:]]
with open(sys.argv[1], errors="replace") as f:
    sys.exit(0 if any(all(p.search(line) for p in pats) for line in f) else 1)
PY
}

regex_quote() { python3 -I -c 'import re, sys; print(re.escape(sys.argv[1]))' "$1"; }
