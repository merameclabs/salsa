# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 13's helpers, on top of gate 11's (which bring gate 10's, 01's and 00's): servers in each
# mode on one test sshd, service principals and their agent files, `salsa-dev agent` runs, and curl
# requests with the headers it prints.
#
#   dev_mode                  the sshd (once), then salsa serve --dev with dev-ssh, state in
#                             $W/dev; sets URL, AF ($STATE/dev-agent.json), CA, LOG_FILE, and BASE
#                             for gate 10's req
#   login_mode                the sshd (once), dev-ssh (ops) and lab-ssh (lab), then login mode on
#                             localhost:$PORT with an IdP that is never contacted, state in
#                             $W/login; sets URL ($PUBLIC), CA, LOG_FILE, and clears BASE and AF
#   principal NAME [ROLE...]  `salsa principal keygen $W/NAME.pem`, then `add NAME` with its JWK
#                             and ROLEs; writes the agent file $W/NAME.json for $URL and $CA;
#                             sets SP (the principal's id)
#   agent_file FILE URL NAME KEY [CA]   writes an agent file
#   ag NAME SUB ARGS...       `salsa-dev agent SUB ARGS…`; stdout $W/NAME.out, stderr $W/NAME.err,
#                             the status in RC
#   tok NAME AF ARGS...       ag NAME token --agent-file AF ARGS…; fails unless it exits 0 and
#                             prints JSON; remembers its token, assertion and proof (seen)
#   answered NAME STATUS [ERROR]   a tok run's HTTP status, and its OAuth error body
#   hdrs NAME AF METHOD URL [ARGS...]   ag NAME headers …; fails unless it exits 0; sets H (the
#                             header file), TOKEN and PROOF, and remembers both
#   call NAME METHOD URL HFILE [CURL ARGS...]   one request with HFILE's headers; sets
#                             HTTP_STATUS; the body in $W/NAME.body, the headers in $W/NAME.hdr
#   www NAME                  the WWW-Authenticate value of call NAME
#   api_error NAME CODE       call NAME's body is the API's error envelope with CODE
#   mark                      remembers the log's length; since_has and refused look after it
#   since_has REGEX...        a log line after the mark matches every REGEX
#   refused WHAT CHECK REASON within 2 s, a `WHAT refused` line (token or request) after the
#                             mark, with CHECK and REASON
#   acli NAME AF ARGS...      `salsa ARGS…` with SALSA_AGENT_FILE=AF; stdout $W/NAME.out, stderr
#                             $W/NAME.err, the status in RC
#   token_claims TOKEN        an access token's claims as JSON (its message, without the
#                             signature)
#   edge_id                   this server's edge id, from its `tickets ready` log line
#   seen VALUE... / no_secrets PATH... [--exclude NAME]   secrets to look for, and the look
source "$REPO_ROOT/checks/11-passkeys-and-lan/lib.sh"

URL=""
AF=""
CA=""
SP=""
H=""
TOKEN=""
PROOF=""
MARK=0
SECRETS=$W/secrets
: >"$SECRETS"

_sshd_once() {
  [[ -n ${SSHD_PID:-} ]] || sshd_start
}

dev_mode() {
  _sshd_once
  STATE=$W/dev
  # No key: sessions log in with certificates, for the principal the sshd lists.
  sshd_allow dev-ssh
  {
    printf '[[target]]\nname = "dev-ssh"\nkind = "ssh"\nhost = "127.0.0.1"\nport = %s\nuser = "%s"\n' \
      "$SSHD_PORT" "$SSHD_USER"
    printf 'host_key_sha256 = "%s"\n' "$SSHD_HOSTKEY"
  } >"$W/dev.toml"
  dev_start "$W/dev.toml"
  URL=$SALSA_URL
  BASE=$SALSA_URL
  AF=$STATE/dev-agent.json
  CA=$STATE/tls/cert.pem
  [[ -f $AF ]] || fail "salsa serve --dev wrote no $AF"
}

login_mode() {
  _sshd_once
  STATE=$W/login
  PORT=$(held_port)
  PUBLIC=https://localhost:$PORT
  fake_oidc "$W/login.toml" "$(printf '[dialer]\nallow_loopback = true')"
  add_target dev-ssh ops
  add_target lab-ssh lab
  login_start "$W/login.toml"
  URL=$PUBLIC
  BASE=""
  AF=""
  CA=$STATE/tls/cert.pem
}

agent_file() { # FILE URL NAME KEY [CA]
  jq -n --arg u "$2" --arg p "$3" --arg k "$4" --arg c "${5:-}" \
    '{url: $u, principal: $p, key_file: $k, ca_file: (if $c == "" then null else $c end)}' >"$1"
}

principal() { # NAME [ROLE...]
  local name=$1 r roles=()
  shift
  for r in "$@"; do roles+=(--role "$r"); done
  tcli "keygen-$name" principal keygen "$W/$name.pem"
  want_rc "keygen-$name" 0
  tcli "add-$name" principal add "$name" --jwk "$W/keygen-$name.out" "${roles[@]}"
  want_rc "add-$name" 0
  SP=$(grep -o 'sp-[0-9a-f]\{24\}' "$W/add-$name.out" | head -n 1)
  [[ -n $SP ]] || fail "salsa principal add $name printed no id: $(cat "$W/add-$name.out")"
  agent_file "$W/$name.json" "$URL" "$name" "$W/$name.pem" "$CA"
}

ag() { # NAME SUB ARGS...
  local name=$1 sub=$2
  shift 2
  RC=0
  "$DEV" agent "$sub" "$@" >"$W/$name.out" 2>"$W/$name.err" </dev/null || RC=$?
}

tok() { # NAME AF ARGS...
  local name=$1 af=$2 v
  shift 2
  ag "$name" token --agent-file "$af" "$@"
  ((RC == 0)) || fail "salsa-dev agent token ($name) exited $RC: $(tail -c 400 "$W/$name.err")"
  jq -e 'type == "object"' "$W/$name.out" >/dev/null 2>&1 ||
    fail "salsa-dev agent token ($name) printed no JSON: $(head -c 400 "$W/$name.out")"
  while IFS= read -r v; do
    [[ -z $v ]] || seen "$v"
  done < <(jq -r '.body.access_token? // empty, .assertion // empty, .proof // empty' "$W/$name.out")
}

answered() { # NAME STATUS [ERROR]
  jq -e --argjson s "$2" '.status == $s' "$W/$1.out" >/dev/null ||
    fail "$1: HTTP $(jq -c .status "$W/$1.out"), want $2: $(jq -c .body "$W/$1.out" | head -c 300)"
  if [[ -n ${3:-} ]]; then
    jq -e --arg e "$3" '(.body | type == "object") and (.body | keys == ["error", "error_description"])
        and .body.error == $e and (.body.error_description | type == "string" and length > 0)' \
      "$W/$1.out" >/dev/null || fail "$1: want the OAuth error $3, got $(jq -c .body "$W/$1.out" | head -c 300)"
  fi
}

hdrs() { # NAME AF METHOD URL [ARGS...]
  local name=$1 af=$2 m=$3 u=$4
  shift 4
  ag "$name" headers --agent-file "$af" --method "$m" --url "$u" "$@"
  ((RC == 0)) || fail "salsa-dev agent headers ($name) exited $RC: $(tail -c 400 "$W/$name.err")"
  H=$W/$name.out
  TOKEN=$(sed -n 's/^Authorization: [A-Za-z]* //p' "$H" | tr -d '\r')
  PROOF=$(sed -n 's/^DPoP: //p' "$H" | tr -d '\r')
  [[ -n $TOKEN ]] || fail "salsa-dev agent headers ($name) printed no Authorization line: $(head -c 300 "$H")"
  seen "$TOKEN"
  [[ -z $PROOF ]] || seen "$PROOF"
}

call() { # NAME METHOD URL HFILE [CURL ARGS...]
  local name=$1 m=$2 u=$3 h=$4
  shift 4
  LAST="$m $u ($name)"
  : >"$W/$name.hdr"
  HTTP_STATUS=$(curl -sS -k -X "$m" -H "@$h" -o "$W/$name.body" -D "$W/$name.hdr" -w '%{http_code}' "$@" "$u") ||
    fail "curl $LAST failed"
}

www() { # NAME
  grep -i '^www-authenticate:' "$W/$1.hdr" | head -n 1 | cut -d: -f2- | sed 's/^ *//' | tr -d '\r'
}

api_error() { # NAME CODE
  jq -e --arg c "$2" '(keys == ["error"]) and (.error | keys == ["code", "message", "retryable"])
    and .error.code == $c and .error.retryable == false and (.error.message | type == "string" and length > 0)' \
    "$W/$1.body" >/dev/null 2>&1 || fail "$1: want the API error envelope with code $2, got: $(head -c 400 "$W/$1.body")"
}

mark() {
  MARK=$(wc -l <"${LOG_FILE:?}")
}

since_has() { # REGEX...
  tail -n +"$((MARK + 1))" "${LOG_FILE:?}" | python3 -I -c '
import re
import sys

pats = [re.compile(p) for p in sys.argv[1:]]
sys.exit(0 if any(all(p.search(line) for p in pats) for line in sys.stdin) else 1)' "$@"
}

refused() { # WHAT CHECK REASON
  local i
  for ((i = 0; i < 40; i++)); do
    since_has "$1 refused" "check=\"?$2\"?( |\$)" "reason=\"?$3\"?( |\$)" && return 0
    sleep 0.05
  done
  fail "no '$1 refused' log line with check $2 and reason $3 after the mark; the log's end: $(tail -n 4 "$LOG_FILE")"
}

acli() { # NAME AF ARGS...
  local name=$1 af=$2
  shift 2
  RC=0
  SALSA_AGENT_FILE=$af "$SALSA_BIN" "$@" >"$W/$name.out" 2>"$W/$name.err" </dev/null || RC=$?
}

token_claims() { # TOKEN
  python3 -I -c '
import base64, json, sys
t = sys.argv[1]
assert t.startswith("v4.public."), t[:20]
body = t[len("v4.public."):]
assert "." not in body, "the token has a footer"
raw = base64.urlsafe_b64decode(body + "=" * (-len(body) % 4))
print(json.dumps(json.loads(raw[:-64])))' "$1"
}

edge_id() {
  grep 'tickets ready' "${LOG_FILE:?}" | grep -o 'e-[0-9a-f]\{24\}' | tail -n 1
}

seen() { # VALUE...
  printf '%s\n' "$@" >>"$SECRETS"
}

no_secrets() { # PATH... [--exclude NAME]
  local paths=() excl=()
  while (($#)); do
    if [[ $1 == --exclude ]]; then
      excl+=("--exclude=$2")
      shift 2
    else
      paths+=("$1")
      shift
    fi
  done
  [[ -s $SECRETS ]] || fail "no tokens, assertions or proofs were collected to look for"
  if grep -rlF "${excl[@]}" -f "$SECRETS" "${paths[@]}" 2>/dev/null; then
    fail "a token, an assertion, a proof or a private key is in the files above"
  fi
}
