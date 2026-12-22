# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 20 helpers, on top of gate 19's (which bring gates 14, 13, 11, 10, 01 and 00's): connector
# tokens through the page's API (conn.py), tool results, service principals' MCP calls with
# DPoP headers, and the store's rows.
#
#   C20                          this directory
#   conn_env [TOML]              gate 19's oauth_env, then alice granted lab too (alice: dev-ssh and
#                                lab-ssh; bob: lab-ssh); signs alice and bob in; sets URL ($PUBLIC,
#                                for gate 13's helpers), ALICE and BOB (their session cookies) and
#                                AU (alice's u-… id)
#                                (gate 19's oauth_serve comes after it, as after oauth_env)
#   cn ARGS...                   python3 -I conn.py --base $PUBLIC --ca $CA ARGS…
#   cnj NAME ARGS...             cn ARGS…, its JSON in $W/NAME.json; fails unless it exits 0
#   mint NAME COOKIE TNAME TOOLS TARGETS [TTL]   mints a connector token named TNAME (TOOLS and
#                                TARGETS comma-separated; TTL 3600 by default); fails unless 201;
#                                sets CT (the token) and CT_ID (its ct-… id), and adds CT to
#                                $W/tokens.txt
#   minted NAME                  what mint does with the answer, for one conn.py mints left:
#                                $W/NAME.json is a 201 with a token and an id; sets CT and CT_ID,
#                                and adds CT to $W/tokens.txt
#   ok_tool NAME                 $W/NAME.json (oauth.py tool, or sp_tool) is a result, not an error
#   err_tool NAME CODE           … is a tool error with CODE
#   bearer_refused NAME          $W/NAME.json (oauth.py mcp) is 401 with exactly Bearer's
#                                invalid_token challenge
#   sp_tool NAME AF TOOL ARGS    tools/call as AF's service principal, with fresh DPoP headers from
#                                salsa-dev; $W/NAME.json is {status, is_error, sc, body}, as
#                                oauth.py tool's
#   db SQL [ARG...]              runs SQL on $STATE/salsa.db, ARGs bound in order, and prints each
#                                row as a JSON array (bytes as hex)
#   session_of HANDLE            the s-… session id of HANDLE's `agent session open` log line
#   job_refused JOB REASON       within 2 s, a `job refused` line after the mark, for JOB with REASON
source "$REPO_ROOT/checks/19-mcp-authorization-server/lib.sh"

C20=$REPO_ROOT/checks/20-connector-tokens-runs-and-jobs
CT=""
CT_ID=""
ALICE=""
BOB=""
AU=""
: >"$W/tokens.txt"

conn_env() { # [TOML]
  oauth_env "${1:-}"
  URL=$PUBLIC
  tcli grant-alice-lab user grant alice@example.test lab
  want_rc grant-alice-lab 0
  cookie_of alice@example.test
  ALICE=$COOKIE
  cookie_of bob@example.test
  BOB=$COOKIE
  AU=$(user_id alice@example.test)
}

cn() { python3 -I "$C20/conn.py" --base "${PUBLIC:?}" --ca "${CA:?}" "$@"; }

cnj() { # NAME ARGS...
  local name=$1
  shift
  cn "$@" >"$W/$name.json" 2>"$W/$name.err" || fail "conn.py $* ($name) failed: $(tail -c 600 "$W/$name.err")"
}

mint() { # NAME COOKIE TNAME TOOLS TARGETS [TTL]
  local name=$1 c=$2 tname=$3 tools=$4 targets=$5 ttl=${6:-3600} x args=()
  local -a list
  IFS=, read -ra list <<<"$tools"
  for x in "${list[@]}"; do args+=(--tool "$x"); done
  IFS=, read -ra list <<<"$targets"
  for x in "${list[@]}"; do args+=(--target "$x"); done
  cnj "$name" mint --cookie="$c" --name "$tname" "${args[@]}" --ttl "$ttl"
  minted "$name"
}

minted() { # NAME
  local name=$1
  jqe "$name" '.status == 201'
  CT=$(jqr "$name" .body.token)
  CT_ID=$(jqr "$name" .body.id)
  [[ $CT =~ ^salsa_ct_[A-Za-z0-9_-]{43}$ && $CT_ID =~ ^ct-[0-9a-f]{24}$ ]] ||
    fail "$name: the mint gave the id '$CT_ID' and a token of ${#CT} characters"
  printf '%s\n' "$CT" >>"$W/tokens.txt"
}

ok_tool() { # NAME
  jqe "$1" '.status == 200 and .is_error == false'
}

err_tool() { # NAME CODE
  jqe "$1" '.status == 200 and .is_error == true and .sc.code == $c' --arg c "$2"
}

bearer_refused() { # NAME
  jqe "$1" '.status == 401 and .www == [$bt]' --arg bt "Bearer error=\"invalid_token\", resource_metadata=\"${PRM:?}\""
}

sp_tool() { # NAME AF TOOL ARGS
  local name=$1 af=$2 tool=$3 arguments=$4
  hdrs "$name.h" "$af" POST "${RES:?}"
  op mcp --scheme DPoP --token "$TOKEN" --header "DPoP=$PROOF" tools/call \
    "$(jq -nc --arg n "$tool" --argjson a "$arguments" '{name: $n, arguments: $a}')" >"$W/$name.raw" 2>"$W/$name.err" ||
    fail "oauth.py mcp ($name) failed: $(tail -c 600 "$W/$name.err")"
  jq '{status, is_error: (if (.body | type) == "object" and (.body.result | type) == "object"
        then (.body.result.isError // false) else null end),
      sc: (if (.body | type) == "object" then .body.result.structuredContent? else null end), body}' \
    "$W/$name.raw" >"$W/$name.json"
}

db() { # SQL [ARG...]
  python3 -I - "$STATE/salsa.db" "$@" <<'PY'
import json
import sqlite3
import sys

c = sqlite3.connect(sys.argv[1], timeout=10)
rows = c.execute(sys.argv[2], sys.argv[3:]).fetchall()
c.commit()
for row in rows:
    print(json.dumps([v.hex() if isinstance(v, bytes) else v for v in row]))
PY
}

session_of() { # HANDLE
  loglines 'agent session open' | jq -r --arg h "$1" 'select(.handle == $h) | .session' | tail -n 1
}

job_refused() { # JOB REASON
  local i
  for ((i = 0; i < 40; i++)); do
    since_has 'job refused' "job=\"?$1" "reason=\"?$2\"?( |\$)" && return 0
    sleep 0.05
  done
  fail "no 'job refused' line for $1 with reason $2 after the mark; the log's end: $(tail -n 4 "$LOG_FILE")"
}
