# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 10's helpers, on top of gate 01's (the test sshd, and gate 00's salsa_start, salsa_stop, fail
# and alive): a test IdP, salsa serve in login mode, the CLIs, curl requests as a browser makes
# them, a whole OIDC sign-in through curl, and SWP through `salsa-dev probe term`.
#
#   W, RESP, HDRS              a work directory; the last response's body and headers
#   free_port                  a free TCP port on 127.0.0.1, let go (gate 00's)
#   held_port                  a port held for login_start's salsa serve (gate 00's): PORT
#   tcli NAME ARGS...          runs `salsa ARGS…` with SALSA_STATE_DIR=$STATE; stdout in
#                              $W/NAME.out, stderr in $W/NAME.err, the status in RC
#   want_rc NAME STATUS        fails unless the last `tcli NAME` exited STATUS
#   idp_start [ARGS...]        `salsa-dev testenv idp` for $PUBLIC's callback; sets IDP_PID
#                              IDP_ISSUER IDP_PORT IDP_CLIENT IDP_SECRET_FILE IDP_CA IDP_LOG
#   login_config FILE [TOML]   a login-mode config: [oidc] for the IdP, [dialer] allow_loopback,
#                              then TOML (whole tables)
#   add_target NAME [ROLE...]  `salsa target add --replace` NAME on the test sshd, whose principal
#                              the sshd lists
#   login_start CONFIG [ARGS]  salsa serve in login mode on 127.0.0.1:$PORT (held_port's, whose
#                              sockets it takes) with --public-url
#                              $PUBLIC and --state-dir $STATE; sets SALSA_PID SALSA_URL SWP
#                              LOG_FILE
#   dev_start CONFIG           salsa serve --dev with --state-dir $STATE; sets the same
#   login_env                  sshd, IdP, targets dev-ssh (ops) and lab-ssh (lab), grants alice
#                              ops and bob lab, then login_start
#   req METHOD PATH [CURL...]  $PUBLIC$PATH (or $BASE$PATH when BASE is set); sets HTTP_STATUS
#   header NAME                the last response's first NAME header
#   envelope CODE              the last body is the API error envelope with CODE, not retryable
#   problem CODE               the last body is the contract's problem (api/openapi.json's
#                              Problem) with CODE, not retryable
#   start_flow JAR             GET /auth/oidc/start as a same-origin link; sets SIGNIN_AUTHZ
#   idp_login JAR URL EMAIL [PASSWORD]   Dex's password page; sets SIGNIN_CALLBACK
#   callback JAR URL           the IdP's redirect back (cross-site); sets SIGNIN_DONE
#   sign_in JAR EMAIL          all three; fails unless the callback redirects to /
#   query_param URL NAME       a query parameter of URL, decoded
#   cookie JAR NAME            a cookie's value in a curl cookie jar
#   targets_of JAR             the names the contract's target_list (GET /api/v1/targets) lists,
#                              as a compact JSON array
#   probe JAR ARGS...          `salsa-dev probe term` on $SWP with JAR's session cookie and the
#                              public Origin
#   log_has REGEX...           one line of salsa serve's stderr matches every regex (Python)
#   login_cleanup              the EXIT trap: salsa serve, the IdP and the sshd
source "$REPO_ROOT/checks/01-ssh-terminal/lib.sh"

W=$(mktemp -d "${GATE_TMP:-/tmp}/phase10.XXXXXX")
RESP=$W/response
HDRS=$W/headers
STATE=$W/state
PORT=""
PUBLIC=""
BASE=""
LOG_FILE=""

tcli() { # NAME ARGS...
  local name=$1
  shift
  RC=0
  SALSA_STATE_DIR=$STATE "$SALSA_BIN" "$@" >"$W/$name.out" 2>"$W/$name.err" </dev/null || RC=$?
}

want_rc() { # NAME STATUS
  [[ $RC == "$2" ]] ||
    fail "salsa ($1) exited $RC, want $2. stdout: $(head -c 400 "$W/$1.out"); stderr: $(head -c 400 "$W/$1.err")"
}

idp_start() { # [ARGS...]
  local out=$W/idp.json i
  [[ -n $PUBLIC ]] || fail "idp_start needs PUBLIC"
  "$DEV" testenv idp --json --redirect-uri "$PUBLIC/auth/oidc/callback" "$@" >"$out" 2>"$out.err" &
  IDP_PID=$!
  for ((i = 0; i < 1500; i++)); do # up to 15 s
    jq -e .issuer "$out" >/dev/null 2>&1 && break
    if ! alive "$IDP_PID"; then
      tail -n 20 "$out.err" >&2
      IDP_PID=""
      fail "salsa-dev testenv idp exited early"
    fi
    sleep 0.01
  done
  jq -e .issuer "$out" >/dev/null 2>&1 || fail "salsa-dev testenv idp printed no JSON within 15 s"
  IDP_ISSUER=$(jq -r .issuer "$out")
  IDP_PORT=$(jq -r .port "$out")
  IDP_CLIENT=$(jq -r .client_id "$out")
  IDP_SECRET_FILE=$(jq -r .client_secret_file "$out")
  IDP_CA=$(jq -r .ca_file "$out")
  IDP_LOG=$(jq -r .log_file "$out")
  [[ $IDP_ISSUER == "https://127.0.0.1:$IDP_PORT/"* ]] || fail "unexpected IdP JSON: $(cat "$out")"
}

idp_stop() {
  [[ -n ${IDP_PID:-} ]] || return 0
  kill -TERM "$IDP_PID" 2>/dev/null || true
  wait "$IDP_PID" 2>/dev/null || true
  IDP_PID=""
}

login_config() { # FILE [TOML]
  {
    printf '[oidc]\nissuer = "%s"\nclient_id = "%s"\nclient_secret_file = "%s"\nca_file = "%s"\n\n' \
      "$IDP_ISSUER" "$IDP_CLIENT" "$IDP_SECRET_FILE" "$IDP_CA"
    printf '[dialer]\nallow_loopback = true\n'
    if [[ -n ${2:-} ]]; then printf '\n%s\n' "$2"; fi
  } >"$1"
}

add_target() { # NAME [ROLE...]
  local name=$1 r roles=()
  shift
  for r in "$@"; do roles+=(--role "$r"); done
  # No key: sessions log in with certificates, for the principal the sshd lists.
  sshd_allow "$name"
  tcli "add-$name" target add "$name" --host 127.0.0.1 --port "$SSHD_PORT" --user "$SSHD_USER" \
    --host-key "$SSHD_HOSTKEY" "${roles[@]}" --replace
  want_rc "add-$name" 0
}

# Waits for the startup line of the server whose stdout is $SALSA_STATE/stdout.
_await_startup() { # WHAT
  local line="" i
  for ((i = 0; i < 1000; i++)); do # up to 10 s
    line=$(jq -cR 'fromjson? | select(.event? == "listening")' "$SALSA_STATE/stdout" 2>/dev/null | head -n 1)
    [[ -n $line ]] && break
    if ! alive "$SALSA_PID"; then
      echo "salsa serve ($1) exited before listening. Its stderr:" >&2
      tail -n 40 "$SALSA_STATE/stderr" >&2
      SALSA_PID=""
      fail "salsa serve ($1) did not start"
    fi
    sleep 0.01
  done
  [[ -n $line ]] || fail "salsa serve ($1) printed no startup line within 10 s"
  SALSA_URL=$(jq -r .url <<<"$line")
  SALSA_SWP=$(jq -r .swp <<<"$line")
  LOG_FILE=$SALSA_STATE/stderr
  # The test sshd trusts this server's user CA (gate 01's sshd_trust).
  sshd_trust "$SALSA_STATE"
}

login_start() { # CONFIG [SERVE ARGS...]
  local cfg=$1
  shift
  [[ -n $PORT && -n $PUBLIC ]] || fail "login_start needs PORT and PUBLIC"
  mkdir -p "$STATE"
  SALSA_STATE=$STATE
  : >"$STATE/stdout"
  : >"$STATE/stderr"
  salsa_exec "127.0.0.1:$PORT" # on the sockets held_port holds for PORT
  "${SALSA_EXEC[@]}" "$SALSA_BIN" serve --listen "127.0.0.1:$PORT" --public-url "$PUBLIC" --state-dir "$STATE" \
    --web-root "$REPO_ROOT/web/dist" --config "$cfg" "$@" >"$STATE/stdout" 2>"$STATE/stderr" &
  SALSA_PID=$!
  _await_startup "login mode"
  [[ $SALSA_URL == "https://127.0.0.1:$PORT" ]] || fail "salsa serve listens at $SALSA_URL, not port $PORT"
  SWP="wss://localhost:$PORT/swp"
}

dev_start() { # CONFIG
  mkdir -p "$STATE"
  SALSA_STATE=$STATE
  : >"$STATE/stdout"
  : >"$STATE/stderr"
  "$SALSA_BIN" serve --dev --listen 127.0.0.1:0 --state-dir "$STATE" --web-root "$REPO_ROOT/web/dist" \
    --config "$1" >"$STATE/stdout" 2>"$STATE/stderr" &
  SALSA_PID=$!
  _await_startup "dev mode"
  SWP=$SALSA_SWP
}

login_env() {
  sshd_start
  PORT=$(held_port)
  PUBLIC=https://localhost:$PORT
  idp_start
  login_config "$W/salsa.toml"
  add_target dev-ssh ops
  add_target lab-ssh lab
  tcli grant-alice user grant alice@example.test ops
  want_rc grant-alice 0
  tcli grant-bob user grant bob@example.test lab
  want_rc grant-bob 0
  login_start "$W/salsa.toml"
}

req() { # METHOD PATH [CURL ARGS...]
  local m=$1 p=$2
  shift 2
  LAST="$m $p"
  : >"$HDRS"
  HTTP_STATUS=$(curl -sS -k -X "$m" -o "$RESP" -D "$HDRS" -w '%{http_code}' "$@" "${BASE:-$PUBLIC}$p") ||
    fail "curl $LAST failed"
}

header() { # NAME
  grep -i "^$1:" "$HDRS" | head -n 1 | cut -d: -f2- | sed 's/^ *//' | tr -d '\r'
}

envelope() { # CODE
  jq -e --arg c "$1" '(keys == ["error"]) and (.error | keys == ["code", "message", "retryable"])
    and .error.code == $c and .error.retryable == false and (.error.message | type == "string" and length > 0)' \
    "$RESP" >/dev/null 2>&1 || fail "$LAST: want the error envelope with code $1, got: $(head -c 400 "$RESP")"
}

problem() { # CODE
  jq -e --arg c "$1" '.code == $c and .retryable == false and (.status | type == "number")
    and (.detail | type == "string" and length > 0)' \
    "$RESP" >/dev/null 2>&1 || fail "$LAST: want the contract's problem with code $1, got: $(head -c 400 "$RESP")"
  [[ $(header content-type) == application/problem+json* ]] || fail "$LAST: a problem as $(header content-type)"
}

start_flow() { # JAR
  req GET /auth/oidc/start -b "$1" -c "$1" -H 'Sec-Fetch-Site: same-origin'
  [[ $HTTP_STATUS == 303 ]] || fail "GET /auth/oidc/start answered $HTTP_STATUS: $(head -c 300 "$RESP")"
  SIGNIN_AUTHZ=$(header location)
  [[ $SIGNIN_AUTHZ == "$IDP_ISSUER/"* ]] || fail "the start redirected to '$SIGNIN_AUTHZ', not to the IdP"
}

idp_login() { # JAR URL EMAIL [PASSWORD]
  local jar=$1 url=$2 action loc i
  url=$(curl -sk -b "$jar" -c "$jar" -L -o "$W/idp-form.html" -w '%{url_effective}' "$url") ||
    fail "fetching the IdP's page failed"
  action=$(grep -o 'action="[^"]*"' "$W/idp-form.html" | head -n 1 | sed 's/^action="//; s/"$//; s/&amp;/\&/g')
  [[ -n $action ]] || fail "the IdP's page at $url has no form"
  loc=$(curl -sk -b "$jar" -c "$jar" -o /dev/null -w '%{redirect_url}' --data-urlencode "login=$3" \
    --data-urlencode "password=${4:-password}" "https://127.0.0.1:$IDP_PORT$action") || fail "posting the IdP's form failed"
  for ((i = 0; i < 5; i++)); do
    [[ $loc == "$PUBLIC/auth/oidc/callback"* ]] && break
    [[ -n $loc ]] || fail "the IdP didn't redirect after its login form (as $3)"
    loc=$(curl -sk -b "$jar" -c "$jar" -o /dev/null -w '%{redirect_url}' "$loc") || fail "following the IdP failed"
  done
  [[ $loc == "$PUBLIC/auth/oidc/callback"* ]] || fail "the IdP never redirected to the callback (last: $loc)"
  SIGNIN_CALLBACK=$loc
}

callback() { # JAR URL
  req GET "${2#"$PUBLIC"}" -b "$1" -c "$1" -H 'Sec-Fetch-Site: cross-site'
  SIGNIN_DONE=$(header location)
}

sign_in() { # JAR EMAIL
  start_flow "$1"
  idp_login "$1" "$SIGNIN_AUTHZ" "$2"
  callback "$1" "$SIGNIN_CALLBACK"
  [[ $HTTP_STATUS == 303 && $SIGNIN_DONE == / ]] ||
    fail "signing in as $2: the callback answered $HTTP_STATUS to '$SIGNIN_DONE'. The log: $(tail -n 5 "$LOG_FILE")"
}

query_param() { # URL NAME
  python3 -I -c 'import sys, urllib.parse as u
q = u.parse_qs(u.urlsplit(sys.argv[1]).query, keep_blank_values=True)
print(q.get(sys.argv[2], [""])[0])' "$1" "$2"
}

cookie() { # JAR NAME
  awk -F'\t' -v n="$2" '$6 == n { v = $7 } END { print v }' "$1"
}

targets_of() { # JAR
  req GET '/api/v1/targets?limit=200' -b "$1" -H 'Sec-Fetch-Site: same-origin'
  [[ $HTTP_STATUS == 200 ]] || fail "GET /api/v1/targets answered $HTTP_STATUS: $(head -c 300 "$RESP")"
  jq -e '.next_cursor == null' "$RESP" >/dev/null || fail "GET /api/v1/targets has more than a page: $(head -c 300 "$RESP")"
  jq -c '[.items[].name]' "$RESP"
}

probe() { # JAR ARGS...
  local jar=$1
  shift
  "$DEV" probe term --url "$SWP" --insecure \
    --header "Cookie: __Host-salsa_session=$(cookie "$jar" __Host-salsa_session)" --header "Origin: $PUBLIC" "$@"
}

log_has() { # REGEX...
  python3 -I - "${LOG_FILE:?}" "$@" <<'PY'
import re
import sys

path, pats = sys.argv[1], [re.compile(p) for p in sys.argv[2:]]
with open(path, errors="replace") as f:
    sys.exit(0 if any(all(p.search(line) for p in pats) for line in f) else 1)
PY
}

login_cleanup() {
  salsa_stop || true
  idp_stop
  sshd_stop
}
