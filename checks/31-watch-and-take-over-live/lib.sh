# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 31's helpers, on top of gate 30's (the fake desktop, desk.py, `dj`, `sid_of`), which bring
# 29's (`audit_entries`), 26's (rdp testenvs), 25's (`dev_stats`), 24's (vnc testenvs), 09's (the
# process tree, `adapter_of`) and 05's (`api`, `expect`, `wait_for`):
#
#   C31                            this directory
#   watch_env TOML [ARGS...]       the test sshd and `salsa serve --dev` with TOML's targets and
#                                  dev-ssh (gate 05's), and ARGS for salsa serve
#                                  (--session-linger MS, say); then serve_env
#   page METHOD PATH [BODY]        the page API of that server ($SALSA_URL$PATH, same-origin): the
#                                  body goes to $RESP, the status to HTTP_STATUS
#   lease NAME HANDLE OP [VIEWER]  the contract's agent_session_lease, POST
#                                  /api/v1/me/agent-sessions/HANDLE/lease: its body in
#                                  $W/NAME.json, its status in HTTP_STATUS
#   sessions NAME                  the contract's agent_session_list, GET /api/v1/me/agent-sessions,
#                                  into $W/NAME.json; fails unless 200 with exactly {items,
#                                  next_cursor} and next_cursor null (one page: none hidden)
#   steps FILE LINE...             writes a probe script: each LINE is one JSON step
#   pw NAME ID SCRIPT [ARGS...]    `salsa-dev probe watch` on $SALSA_SWP in the foreground, out dir
#                                  $W/NAME, stdout $W/NAME.out, stderr $W/NAME.err, status in RC
#   pw_bg NAME ID SCRIPT [ARGS...] the same in the background; sets NAME_PROBE (its pid)
#   pw_done NAME SECONDS           waits up to SECONDS for the background probe NAME; true if it
#                                  exited 0 (RC holds its status)
#   viewer_of NAME [SECONDS]       waits for $W/NAME/session.json (default 15 s) and prints its
#                                  viewer_id
#   ev NAME JQ [ARGS...]           jq -e JQ over probe NAME's events, slurped into one array
#   evs NAME                       probe NAME's events, compact, for a failure's message
#   cue NAME                       creates $W/NAME.cue, which a {"wait_file": …} step waits for
#   call NAME TOOL ARGS [...]      dj NAME call TOOL ARGS …: one MCP call as --dev's agent
#   lease_entries FILE HANDLE      the audit's session.lease entries of HANDLE's session, oldest
#                                  first, as a JSON array of [op, state, epoch, actor, job]
#   fake_since FILE LINE           the fake desktop's log FILE from line LINE on (1-based), as an
#                                  array
#   lines FILE                     how many lines FILE has
#   cleanup31                      the EXIT trap: the probes, then gate 30's cleanup
source "$REPO_ROOT/checks/30-agent-desktops-observe-and-act/lib.sh"

C31="$REPO_ROOT/checks/31-watch-and-take-over-live"
PROBES31=()

watch_env() { # TOML [ARGS...]
  local toml=$1
  shift
  sshd_start
  TARGET_HOME=$SSHD_DIR/home
  SPOOL=$TARGET_HOME/.salsa/jobs
  {
    if [[ -n $toml ]]; then printf '%s\n\n' "$toml"; fi
    target_toml dev-ssh "$SSHD_PORT" "$SSHD_HOSTKEY"
  } >"$W/salsa.toml"
  salsa_start --config "$W/salsa.toml" "$@"
  serve_env
}

page() { # METHOD PATH [BODY]
  local args=(-sS -k -o "$RESP" -w '%{http_code}' -X "$1" -H "Origin: $SALSA_URL" -H 'Sec-Fetch-Site: same-origin')
  LAST="$1 $2"
  if [[ $# -ge 3 ]]; then args+=(-H 'Content-Type: application/json' --data-binary "$3"); fi
  HTTP_STATUS=$(curl "${args[@]}" "$SALSA_URL$2") || fail "curl $LAST failed"
}

lease() { # NAME HANDLE OP [VIEWER]
  local body
  if [[ $# -ge 4 ]]; then
    body=$(jq -nc --arg op "$3" --arg v "$4" '{op: $op, viewer: $v}')
  else
    body=$(jq -nc --arg op "$3" '{op: $op}')
  fi
  page POST "/api/v1/me/agent-sessions/$2/lease" "$body"
  cp "$RESP" "$W/$1.json"
}

sessions() { # NAME
  page GET /api/v1/me/agent-sessions
  [[ $HTTP_STATUS == 200 ]] || fail "agent_session_list: HTTP $HTTP_STATUS: $(head -c 400 "$RESP")"
  jq -e 'keys == ["items", "next_cursor"] and .next_cursor == null' "$RESP" >/dev/null ||
    fail "agent_session_list isn't one page of {items, next_cursor}: $(head -c 400 "$RESP")"
  cp "$RESP" "$W/$1.json"
}

steps() { # FILE LINE...
  local f=$1
  shift
  printf '%s\n' "$@" >"$f"
}

pw() { # NAME ID SCRIPT [ARGS...]
  local name=$1 id=$2 script=$3
  shift 3
  rm -rf "${W:?}/$name"
  RC=0
  "$DEV" probe watch --url "$SALSA_SWP" --insecure --join "$id" --script "$script" --out "$W/$name" "$@" \
    >"$W/$name.out" 2>"$W/$name.err" || RC=$?
}

pw_bg() { # NAME ID SCRIPT [ARGS...]
  local name=$1 id=$2 script=$3 pid
  shift 3
  rm -rf "${W:?}/$name"
  "$DEV" probe watch --url "$SALSA_SWP" --insecure --join "$id" --script "$script" --out "$W/$name" "$@" \
    >"$W/$name.out" 2>"$W/$name.err" &
  pid=$!
  PROBES31+=("$pid")
  printf -v "${name}_PROBE" '%s' "$pid"
}

pw_done() { # NAME SECONDS
  local pid_var="${1}_PROBE" pid i
  pid=${!pid_var}
  for ((i = 0; i < $2 * 10; i++)); do
    alive "$pid" || break
    sleep 0.1
  done
  if alive "$pid"; then
    RC=124
    return 1
  fi
  RC=0
  wait "$pid" || RC=$?
  [[ $RC == 0 ]]
}

viewer_of() { # NAME [SECONDS]
  local f=$W/$1/session.json i
  for ((i = 0; i < ${2:-15} * 10; i++)); do
    [[ -s $f ]] && break
    sleep 0.1
  done
  [[ -s $f ]] || fail "probe $1 wrote no session.json: $(tail -c 600 "$W/$1.err" 2>/dev/null)"
  jq -er .viewer_id "$f"
}

ev() { # NAME JQ [ARGS...]
  local name=$1 filter=$2
  shift 2
  jq -es "$filter" "$@" "$W/$name/events.jsonl" >/dev/null 2>&1
}

evs() { jq -c . "$W/$1/events.jsonl" 2>/dev/null | head -c 1500; }

cue() { : >"$W/$1.cue"; }

call() { # NAME TOOL ARGS [...]
  local name=$1
  shift
  dj "$name" call "$@"
}

lease_entries() { # FILE HANDLE
  local sid
  sid=$(sid_of "$2")
  audit_entries "$W/lease-audit.json"
  jq -c --arg s "$sid" '[.entries[] | select(.action == "session.lease" and .subject == $s)
    | [.detail.op, .detail.state, .detail.epoch, .actor, .detail.job]]' "$W/lease-audit.json" >"$1"
}

fake_since() { # FILE LINE
  tail -n "+$2" "$1" | jq -cs .
}

lines() { wc -l <"$1" | tr -d ' '; }

cleanup31() {
  local p
  for p in "${PROBES31[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  for p in "${PROBES31[@]}"; do wait "$p" 2>/dev/null || true; done
  cleanup30
}
