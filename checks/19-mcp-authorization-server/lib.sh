# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 19 helpers, on top of gate 14's (which bring gates 13, 11, 10, 01 and 00's): login mode
# with the test IdP and an [oauth] table, registered clients, signed-in users' session cookies,
# and oauth.py, the scripted OAuth client.
#
#   C19                         this directory
#   oauth_env [TOML]            the test sshd, the IdP, dev-ssh (ops) and lab-ssh (lab), alice
#                               granted ops and bob lab, then login mode on localhost:$PORT with TOML
#                               (whole tables) after [oidc]; sets PUBLIC, RES ($PUBLIC/mcp), PRM, CA
#                               (the server's certificate) and LOG_FILE, and clears BASE
#   oauth_restart [TOML]        stops salsa serve and starts it again on the same state, port and
#                               IdP, with TOML instead
#   client_add NAME [ARGS...]   `salsa client add NAME ARGS…`; fails unless it exits 0; sets MC
#                               (the client's mc-… id)
#   cookie_of EMAIL             signs EMAIL in through the IdP (gate 10's sign_in) and sets
#                               COOKIE, its session cookie's value
#   op ARGS...                  python3 -I oauth.py --base $PUBLIC --ca $CA ARGS… (one JSON object)
#   opj NAME ARGS...            op ARGS…, its JSON in $W/NAME.json; fails unless it exits 0
#   oauth_serve                 after oauth_env: one oauth.py (its `serve`) for the rest of the
#                               script. opj then sends it each request, which it runs as a process
#                               of its own would (the same answer in $W/NAME.json, the same
#                               failure), without the 70 ms a Python takes to start: a script of
#                               80 requests spent 5 of its 7 s there. For a script that calls opj
#                               (or flow) one at a time: in a subshell, opj starts a Python as before
#   serve_send TOOL PID W R NAME ARGS...   one request to a Python's serve (oauth.py's, or gate
#                               21's mcp21.py's), as opj sends it
#   jqe NAME FILTER [JQ ARGS...]   $W/NAME.json passes jq -e FILTER, or fail with FILTER and the
#                               JSON's start
#   jqr NAME FILTER             jq -r FILTER of $W/NAME.json
#   loc_param NAME PARAM        a query parameter of the location in $W/NAME.json (flow's
#                               .params), "" when it isn't there
#   flow NAME EMAIL-COOKIE CLIENT REDIRECT [OAUTH.PY FLOW ARGS...]   oauth.py flow; its JSON in
#                               $W/NAME.json; sets TOKEN and REFRESH (or "") from its token answer
#   audit_has ACTION ACTOR_RE SUBJECT_RE DETAIL_FILTER   within 3 s, `salsa audit list --json` has
#                               an entry with ACTION whose actor and subject match the regexes and
#                               whose detail passes the jq filter
#   composite_of MC USER        "MC/for:USER": a client principal's id
#   user_id EMAIL               the user's u-… id, from `salsa user list --json`
#   bg_add PID                  a background process cleanup19 stops
#   cleanup19                   the EXIT trap: the background processes, salsa serve, the IdP and the
#                               sshds
source "$REPO_ROOT/checks/14-ssh-certificates-and-host-trust/lib.sh"

C19=$REPO_ROOT/checks/19-mcp-authorization-server
RES=""
PRM=""
MC=""
COOKIE=""
TOKEN=""
REFRESH=""
BG=()
OAUTH_TOML=""
OP_PID="" # oauth_serve's process, the shell that started it, and the ends of its two pipes
OP_SHELL=""
OP_W=""
OP_R=""

oauth_env() { # [TOML]
  OAUTH_TOML=${1:-}
  sshd_start
  PORT=$(held_port)
  PUBLIC=https://localhost:$PORT
  RES=$PUBLIC/mcp
  PRM=$PUBLIC/.well-known/oauth-protected-resource/mcp
  idp_start
  login_config "$W/salsa.toml" "$OAUTH_TOML"
  add_target dev-ssh ops
  add_target lab-ssh lab
  tcli grant-alice user grant alice@example.test ops
  want_rc grant-alice 0
  tcli grant-bob user grant bob@example.test lab
  want_rc grant-bob 0
  login_start "$W/salsa.toml"
  CA=$STATE/tls/cert.pem
  BASE="" # devserve's: login mode's requests go to $PUBLIC
}

oauth_restart() { # [TOML]
  salsa_stop || fail "salsa serve didn't stop cleanly"
  OAUTH_TOML=${1:-}
  login_config "$W/salsa.toml" "$OAUTH_TOML"
  login_start "$W/salsa.toml"
}

client_add() { # NAME [ARGS...]
  local name=$1
  shift
  tcli "client-add-$name" client add "$name" "$@"
  want_rc "client-add-$name" 0
  MC=$(grep -o 'mc-[0-9a-f]\{24\}' "$W/client-add-$name.out" | head -n 1)
  [[ -n $MC ]] || fail "salsa client add $name printed no id: $(cat "$W/client-add-$name.out")"
}

cookie_of() { # EMAIL
  local jar=$W/jar-${1%%@*}
  rm -f "$jar"
  sign_in "$jar" "$1"
  COOKIE=$(cookie "$jar" __Host-salsa_session)
  [[ -n $COOKIE ]] || fail "signing in as $1 left no session cookie"
}

op() { python3 -I "$C19/oauth.py" --base "${PUBLIC:?}" --ca "${CA:?}" "$@"; }

oauth_serve() {
  [[ -z $OP_PID ]] || fail "oauth_serve: called twice"
  # The pipes' ends are copied: bash forgets a coprocess's own once it has ended, and a write to
  # none would then go to the script's output.
  coproc OAUTH_SERVE { exec python3 -I "$C19/oauth.py" --base "${PUBLIC:?}" --ca "${CA:?}" serve; }
  OP_PID=$OAUTH_SERVE_PID
  OP_SHELL=$BASHPID
  exec {OP_R}<&"${OAUTH_SERVE[0]}" {OP_W}>&"${OAUTH_SERVE[1]}"
  bg_add "$OP_PID"
}

serve_send() { # TOOL PID W R NAME ARGS...: one request to TOOL's serve (process PID, pipes W and R)
  local tool=$1 pid=$2 w=$3 r=$4 name=$5 rc=""
  shift 5
  # A request is its number of arguments, the two files and the arguments, each ended by a NUL;
  # the answer is its exit status. 120 s is a deadline for a server that answers nothing at all:
  # each of a request's connections has 30 s of its own.
  kill -0 "$pid" 2>/dev/null || fail "$tool serve has ended (before $name)"
  printf '%s\0' "$#" "$W/$name.json" "$W/$name.err" "$@" >&"$w"
  IFS= read -r -t 120 -u "$r" rc || fail "$tool serve ended, or didn't answer $* ($name) within 120 s"
  [[ $rc == 0 ]] || fail "$tool $* ($name) failed: $(tail -c 600 "$W/$name.err")"
}

opj() { # NAME ARGS...
  local name=$1
  shift
  if [[ -n $OP_PID && $BASHPID == "$OP_SHELL" ]]; then
    serve_send oauth.py "$OP_PID" "$OP_W" "$OP_R" "$name" "$@"
    return 0
  fi
  op "$@" >"$W/$name.json" 2>"$W/$name.err" || fail "oauth.py $* ($name) failed: $(tail -c 600 "$W/$name.err")"
}

jqe() { # NAME FILTER [JQ ARGS...]
  local name=$1 filter=$2
  shift 2
  jq -e "$@" "$filter" "$W/$name.json" >/dev/null 2>&1 ||
    fail "$name: want $filter, got $(head -c 900 "$W/$name.json")"
}

jqr() { jq -r "$2" "$W/$1.json"; }

loc_param() { jq -r --arg p "$2" '(.params[$p] // [""])[0]' "$W/$1.json"; }

flow() { # NAME COOKIE CLIENT REDIRECT [ARGS...]
  local name=$1 c=$2 client=$3 redirect=$4
  shift 4
  opj "$name" flow --cookie="$c" --client-id "$client" --redirect-uri "$redirect" "$@"
  TOKEN=$(jq -r '.token.body.access_token? // empty' "$W/$name.json")
  REFRESH=$(jq -r '.token.body.refresh_token? // empty' "$W/$name.json")
}

audit_has() { # ACTION ACTOR_RE SUBJECT_RE DETAIL_FILTER
  local i
  for ((i = 0; i < 30; i++)); do
    "$SALSA_BIN" audit list --json --limit 0 --state-dir "$STATE" >"$W/audit.json" 2>"$W/audit.err" </dev/null || true
    if jq -e --arg a "$1" --arg ar "$2" --arg sr "$3" \
      "any(.entries[]; .action == \$a and (.actor | test(\$ar)) and (.subject | test(\$sr)) and (.detail | $4))" \
      "$W/audit.json" >/dev/null 2>&1; then
      return 0
    fi
    sleep 0.1
  done
  fail "no audit entry $1 (actor ~ $2, subject ~ $3, detail $4); the newest: $(jq -c '.entries[-3:]' "$W/audit.json" 2>/dev/null | head -c 900)"
}

composite_of() { echo "$1/for:$2"; }

user_id() { # EMAIL
  "$SALSA_BIN" user list --json --state-dir "$STATE" </dev/null |
    jq -er --arg e "$1" '.users[] | select(.email == $e) | .id' || fail "no user $1 in salsa user list"
}

bg_add() { BG+=("$1"); }

cleanup19() {
  local p
  for p in "${BG[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  for p in "${BG[@]}"; do wait "$p" 2>/dev/null || true; done
  cleanup14
}
