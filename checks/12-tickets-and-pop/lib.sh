# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 12's helpers, on top of gate 10's (which bring gate 01's and gate 00's): servers in each mode
# on one test sshd, and `salsa-dev ticket` runs whose JSON lands in files.
#
#   K1, K2, K3                three PoP key files (salsa-dev ticket redeem creates them)
#   TK_ARGS                   extra arguments for every `salsa-dev ticket` run (an array): in login
#                             mode, the session cookie and the public Origin
#   dev_mode                  the sshd (once), then salsa serve --dev with dev-ssh, dev-ssh-badpin
#                             and hello, state in $W/dev; sets HTTPS_URL SWP LOG_FILE, and BASE for
#                             gate 10's req
#   login_mode                the sshd (once), the IdP, dev-ssh (ops) and lab-ssh (lab), alice and
#                             bob granted, then login mode on localhost:$PORT, state in $W/login;
#                             sets HTTPS_URL ($PUBLIC) SWP LOG_FILE, and clears BASE
#   tk NAME SUB ARGS...       `salsa-dev ticket SUB --insecure ARGS… "${TK_ARGS[@]}"`; stdout in
#                             $W/NAME.json, stderr in $W/NAME.err; fails unless it exits 0
#   launch NAME ARGS...       tk launch --url $HTTPS_URL ARGS…; sets CODE (empty unless 200)
#   redeem NAME KEY [CODE]    tk redeem with $CODE (or CODE); sets TICKET and EDGE (empty unless 200)
#   ticket_for NAME KEY ARGS...  launch then redeem; fails unless both answer 200
#   connect NAME KEY ARGS...  tk connect --url $SWP --ticket $TICKET --edge $EDGE --key KEY ARGS…
#   jqf NAME FILTER [WHAT]    fails unless jq -e FILTER holds on $W/NAME.json
#   claims                    the claims of $TICKET as JSON (its message, without the signature)
#   refused NAME REASON       the run NAME was refused before Welcome (ticket_refused, 4003), and
#                             the log has `ticket refused` with REASON
#   seen VALUE...             remembers secrets (codes, tickets) for no_secrets
#   no_secrets PATH...        fails if any remembered secret is in a file under PATH
source "$REPO_ROOT/checks/10-identity/lib.sh"

C0="$REPO_ROOT/checks/00-walking-skeleton"
K1=$W/k1.pem
K2=$W/k2.pem
K3=$W/k3.pem
TK_ARGS=()
HTTPS_URL=""
CODE=""
TICKET=""
EDGE=""
SECRETS=$W/secrets
: >"$SECRETS"

_sshd_once() {
  [[ -n ${SSHD_PID:-} ]] || sshd_start
}

dev_mode() {
  _sshd_once
  STATE=$W/dev
  # No keys: sessions log in with certificates, for the principals the sshd lists.
  sshd_allow dev-ssh dev-ssh-badpin
  {
    printf '[[target]]\nname = "dev-ssh"\nkind = "ssh"\nhost = "127.0.0.1"\nport = %s\nuser = "%s"\n' \
      "$SSHD_PORT" "$SSHD_USER"
    printf 'host_key_sha256 = "%s"\n\n' "$SSHD_HOSTKEY"
    printf '[[target]]\nname = "dev-ssh-badpin"\nkind = "ssh"\nhost = "127.0.0.1"\nport = %s\nuser = "%s"\n' \
      "$SSHD_PORT" "$SSHD_USER"
    printf 'host_key_sha256 = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"\n\n'
    # hello.toml's target: never dialed.
    sed -n '/^\[\[target\]\]/,$p' "$C0/hello.toml"
  } >"$W/dev.toml"
  dev_start "$W/dev.toml"
  SWP=$SALSA_SWP
  HTTPS_URL=$SALSA_URL
  BASE=$SALSA_URL
  TK_ARGS=()
}

login_mode() {
  _sshd_once
  STATE=$W/login
  PORT=$(held_port)
  PUBLIC=https://localhost:$PORT
  idp_start
  login_config "$W/login.toml"
  add_target dev-ssh ops
  add_target lab-ssh lab
  tcli grant-alice user grant alice@example.test ops
  want_rc grant-alice 0
  tcli grant-bob user grant bob@example.test lab
  want_rc grant-bob 0
  login_start "$W/login.toml"
  HTTPS_URL=$PUBLIC
  BASE=""
  TK_ARGS=()
}

tk() { # NAME SUB ARGS...
  local name=$1 sub=$2 rc=0
  shift 2
  "$DEV" ticket "$sub" --insecure "$@" "${TK_ARGS[@]}" >"$W/$name.json" 2>"$W/$name.err" || rc=$?
  ((rc == 0)) || fail "salsa-dev ticket $sub ($name) exited $rc: $(tail -c 400 "$W/$name.err")"
  jq -e . "$W/$name.json" >/dev/null 2>&1 || fail "salsa-dev ticket $sub ($name) printed no JSON: $(head -c 400 "$W/$name.json")"
}

launch() { # NAME ARGS...
  local name=$1
  shift
  tk "$name" launch --url "$HTTPS_URL" "$@"
  CODE=$(jq -r 'if .status == 200 then .body.code else "" end' "$W/$name.json")
  [[ -z $CODE ]] || seen "$CODE"
}

redeem() { # NAME KEY [CODE]
  tk "$1" redeem --url "$HTTPS_URL" --code "${3:-$CODE}" --key "$2"
  TICKET=$(jq -r 'if .status == 200 then .body.ticket else "" end' "$W/$1.json")
  EDGE=$(jq -r 'if .status == 200 then .body.edge else "" end' "$W/$1.json")
  [[ -z $TICKET ]] || seen "$TICKET"
}

ticket_for() { # NAME KEY ARGS...
  local name=$1 key=$2
  shift 2
  launch "$name-launch" "$@"
  [[ -n $CODE ]] || fail "launch $* answered $(head -c 300 "$W/$name-launch.json")"
  redeem "$name-redeem" "$key"
  [[ -n $TICKET ]] || fail "redeeming the code for $* answered $(head -c 300 "$W/$name-redeem.json")"
}

connect() { # NAME KEY ARGS...
  local name=$1 key=$2
  shift 2
  tk "$name" connect --url "$SWP" --ticket "$TICKET" --edge "$EDGE" --key "$key" "$@"
}

jqf() { # NAME FILTER [WHAT]
  jq -e "$2" "$W/$1.json" >/dev/null 2>&1 || fail "${3:-$1}: want $2, got $(head -c 600 "$W/$1.json")"
}

claims() {
  python3 -I -c '
import base64, json, sys
t = sys.argv[1]
assert t.startswith("v4.public."), t[:20]
body = t[len("v4.public."):]
assert "." not in body, "the ticket has a footer"
raw = base64.urlsafe_b64decode(body + "=" * (-len(body) % 4))
print(json.dumps(json.loads(raw[:-64])))' "$TICKET"
}

refused() { # NAME REASON
  jqf "$1" '.welcome == false and .error == "ticket_refused" and .close.code == 4003' "$1 (refused as $2)"
  sleep 0.2
  log_has 'ticket refused' "reason=\"?$2\"?( |$)" || fail "$1: no 'ticket refused' log line with reason $2"
}

seen() { # VALUE...
  printf '%s\n' "$@" >>"$SECRETS"
}

no_secrets() { # PATH...
  [[ -s $SECRETS ]] || fail "no codes or tickets were collected to look for"
  if grep -rlF -f "$SECRETS" "$@" 2>/dev/null; then
    fail "a launch code or a ticket is in the files above"
  fi
}
