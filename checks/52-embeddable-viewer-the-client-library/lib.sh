# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 52's helpers, on top of gate 13's (which bring 11's, 10's, 01's and 00's): servers whose
# [embed] lists one origin, embed tickets from the endpoint (curl, with `salsa-dev agent
# headers`), and SWP connections from a given Origin with `salsa-dev ticket connect`.
#
#   HOST, OTHER               the listed embedding origin, and one that isn't listed (nothing
#                             listens at either: they are only Origin headers)
#   K1, K2                    two PoP key files (salsa-dev creates them)
#   embed_toml PRINCIPAL...   the [embed] table: origins [HOST], principals PRINCIPAL…
#   dev_embed [no-embed]      the sshd (once), salsa serve --dev with dev-ssh, and [embed] for the
#                             dev principal unless no-embed; sets URL, BASE, AF, CA, WSS, LOG_FILE
#   login_embed               the sshd (once), the IdP, dev-ssh (ops) and lab-ssh (lab), alice
#                             granted ops, [embed] for the principal portal; login mode on
#                             localhost:$PORT; sets URL ($PUBLIC), CA, WSS, LOG_FILE, clears BASE
#   etk NAME AF KEY [--user U] [--target T | --resume S --viewer V] [--header 'N: V']...
#                             POST /api/v1/embed/tickets at AF's url as AF's principal (a token and a
#                             DPoP proof from `salsa-dev agent headers`), with KEY's public JWK
#                             (jwk.py makes KEY when it's missing) and the user, sent as given;
#                             writes $W/NAME.json ({"status", "body", "jwk"}); sets TICKET and EDGE
#                             (empty unless 200) and remembers the ticket (seen)
#   econnect NAME KEY ORIGIN ARGS...   `salsa-dev ticket connect` to $WSS with $TICKET and $EDGE,
#                             with `Origin: ORIGIN` unless ORIGIN is empty; stdout in $W/NAME.json
#   erefused NAME REASON      the run NAME was refused before Welcome (ticket_refused, 4003), and
#                             the log has `ticket refused` with REASON
#   ejqf NAME FILTER          fails unless jq -e FILTER holds on $W/NAME.json
#   eclaims                   the claims of $TICKET as JSON
#   upgrade ORIGIN [CURL ARGS...]   the HTTP status of a WebSocket upgrade to $WSS from ORIGIN
source "$REPO_ROOT/checks/13-service-principals-and-dpop/lib.sh"

HOST=http://localhost:9
OTHER=http://localhost:10
K1=$W/k1.pem
K2=$W/k2.pem
TICKET=""
EDGE=""
WSS=""

embed_toml() { # PRINCIPAL...
  local list="" p
  for p in "$@"; do list+="${list:+, }\"$p\""; done
  printf '[embed]\norigins = ["%s"]\nprincipals = [%s]\n' "$HOST" "$list"
}

dev_embed() { # [no-embed]
  _sshd_once
  STATE=$W/dev${1:+-$1}
  sshd_allow dev-ssh
  {
    printf '[[target]]\nname = "dev-ssh"\nkind = "ssh"\nhost = "127.0.0.1"\nport = %s\nuser = "%s"\n' \
      "$SSHD_PORT" "$SSHD_USER"
    printf 'host_key_sha256 = "%s"\n\n' "$SSHD_HOSTKEY"
    [[ ${1:-} == no-embed ]] || embed_toml dev
  } >"$W/dev${1:+-$1}.toml"
  dev_start "$W/dev${1:+-$1}.toml"
  URL=$SALSA_URL
  BASE=$SALSA_URL
  AF=$STATE/dev-agent.json
  CA=$STATE/tls/cert.pem
  WSS=$SALSA_SWP
  [[ -f $AF ]] || fail "salsa serve --dev wrote no $AF"
}

login_embed() {
  _sshd_once
  STATE=$W/login
  PORT=$(held_port)
  PUBLIC=https://localhost:$PORT
  idp_start
  login_config "$W/login.toml" "$(embed_toml portal)"
  add_target dev-ssh ops
  add_target lab-ssh lab
  tcli grant-alice user grant alice@example.test ops
  want_rc grant-alice 0
  login_start "$W/login.toml"
  URL=$PUBLIC
  BASE=""
  AF=""
  CA=$STATE/tls/cert.pem
  WSS=wss://localhost:$PORT/swp
}

etk() { # NAME AF KEY [--user U] [--target T | --resume S --viewer V] [--header 'N: V']...
  local name=$1 af=$2 key=$3 jwk url status user="" target="" resume="" viewer="" extra=()
  shift 3
  while (($#)); do
    case $1 in
      --user) user=$2 ;;
      --target) target=$2 ;;
      --resume) resume=$2 ;;
      --viewer) viewer=$2 ;;
      --header) extra+=(-H "$2") ;;
      *) fail "etk: unknown argument $1" ;;
    esac
    shift 2
  done
  jwk=$(python3 -I "$REPO_ROOT/checks/52-embeddable-viewer-the-client-library/jwk.py" "$key") ||
    fail "jwk.py $key failed"
  url="$(jq -r .url "$af")/api/v1/embed/tickets"
  jq -cn --arg u "$user" --arg t "$target" --arg r "$resume" --arg v "$viewer" --argjson k "$jwk" \
    'if $t != "" then {target: $t} else {resume: $r, viewer: $v} end + {user: $u, jwk: $k}' >"$W/$name.req"
  "$DEV" agent headers --agent-file "$af" --method POST --url "$url" >"$W/$name.h" 2>"$W/$name.err" </dev/null ||
    fail "salsa-dev agent headers ($name) failed: $(tail -c 400 "$W/$name.err")"
  status=$(curl -sS -k -o "$W/$name.body" -w '%{http_code}' -X POST -H @"$W/$name.h" \
    -H 'Content-Type: application/json' "${extra[@]}" --data-binary @"$W/$name.req" "$url") ||
    fail "curl POST $url ($name) failed"
  jq -n --argjson s "$status" --slurpfile b "$W/$name.body" --argjson k "$jwk" '{status: $s, body: $b[0], jwk: $k}' \
    >"$W/$name.json" 2>/dev/null || fail "$name: the answer ($status) isn't JSON: $(head -c 400 "$W/$name.body")"
  TICKET=$(jq -r 'if .status == 200 then .body.ticket else "" end' "$W/$name.json")
  EDGE=$(jq -r 'if .status == 200 then .body.edge else "" end' "$W/$name.json")
  [[ -z $TICKET ]] || seen "$TICKET"
}

econnect() { # NAME KEY ORIGIN ARGS...
  local name=$1 key=$2 origin=$3 rc=0 hdr=()
  shift 3
  [[ -z $origin ]] || hdr=(--header "Origin: $origin")
  "$DEV" ticket connect --url "$WSS" --insecure --ticket "$TICKET" --edge "${EDGE:-e-000000000000000000000000}" \
    --key "$key" "${hdr[@]}" "$@" >"$W/$name.json" 2>"$W/$name.err" </dev/null || rc=$?
  ((rc == 0)) || fail "salsa-dev ticket connect ($name) exited $rc: $(tail -c 400 "$W/$name.err")"
}

ejqf() { # NAME FILTER
  jq -e "$2" "$W/$1.json" >/dev/null 2>&1 || fail "$1: want $2, got $(head -c 600 "$W/$1.json")"
}

erefused() { # NAME REASON
  ejqf "$1" '.welcome == false and .error == "ticket_refused" and .close.code == 4003'
  local i
  for ((i = 0; i < 100; i++)); do # up to 2 s
    log_has 'ticket refused' "reason=\"?$2\"?( |$)" && return 0
    sleep 0.02
  done
  fail "$1: no 'ticket refused' log line with reason $2"
}

eclaims() {
  python3 -I -c '
import base64, json, sys
t = sys.argv[1]
assert t.startswith("v4.public."), t[:20]
body = t[len("v4.public."):]
assert "." not in body, "the ticket has a footer"
raw = base64.urlsafe_b64decode(body + "=" * (-len(body) % 4))
print(json.dumps(json.loads(raw[:-64])))' "$TICKET"
}

upgrade() { # ORIGIN [CURL ARGS...]
  local origin=$1
  shift
  curl -sk --http1.1 -o /dev/null -w '%{http_code}' --max-time 3 -H 'Connection: Upgrade' \
    -H 'Upgrade: websocket' -H 'Sec-WebSocket-Version: 13' -H 'Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==' \
    -H "Origin: $origin" "$@" "${WSS/wss:/https:}" || true
}
