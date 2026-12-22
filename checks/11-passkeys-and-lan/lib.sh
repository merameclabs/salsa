# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 11's helpers, on top of gate 10's (the test sshd and IdP, login mode, curl as a browser makes
# requests, a whole OIDC sign-in, and SWP through `salsa-dev probe term`):
#
#   LAN_HOST                      the public URL's host in these checks: salsa.test
#   LAN_ADDR LAN_ADDR2 LAN_ADDR6  the addresses netns.sh puts on lo: 10.200.0.1, 10.200.0.2,
#                                 fd00:5a15::1
#   test_cert DIR NAME...         `salsa-dev testenv cert`; sets CERT_CA CERT_FILE CERT_KEY
#                                 CERT_SHA256
#   lan_resolve PORT ADDR         curl (through $CURL_HOME/.curlrc) sends LAN_HOST:PORT to ADDR;
#                                 sets RESOLVE for `probe JAR --resolve "$RESOLVE" …`
#   fake_oidc FILE [TOML]         a login-mode config whose IdP (127.0.0.1:9) is never contacted,
#                                 then TOML (whole tables)
#   serve_at LISTEN CONFIG [ARGS] salsa serve in login mode on LISTEN, with --public-url $PUBLIC
#                                 and --state-dir $STATE; sets SALSA_PID SALSA_URL SWP LOG_FILE
#   serve_rc NAME ARGS...         salsa serve with ARGS for at most 10 s; RC is its status and
#                                 $W/NAME.err its stderr; fails if it started
#   want_err NAME STATUS TEXT     the last serve_rc NAME exited STATUS, and its stderr has TEXT
#   served_sha256 ADDR PORT SNI   the SHA-256 (hex) of the certificate the server presents
#   pem_sha256 FILE               the SHA-256 (hex) of the first certificate in a PEM file
source "$REPO_ROOT/checks/10-identity/lib.sh"

LAN_HOST=salsa.test
LAN_ADDR=10.200.0.1
LAN_ADDR2=10.200.0.2
LAN_ADDR6=fd00:5a15::1

test_cert() { # DIR NAME...
  local dir=$1 out n args=()
  shift
  for n in "$@"; do args+=(--name "$n"); done
  out=$("$DEV" testenv cert --dir "$dir" "${args[@]}") || fail "salsa-dev testenv cert --dir $dir failed"
  CERT_CA=$(jq -er .ca_file <<<"$out") || fail "salsa-dev testenv cert printed no ca_file: $out"
  CERT_FILE=$(jq -er .cert_file <<<"$out") || fail "salsa-dev testenv cert printed no cert_file: $out"
  CERT_KEY=$(jq -er .key_file <<<"$out") || fail "salsa-dev testenv cert printed no key_file: $out"
  CERT_SHA256=$(jq -er .sha256 <<<"$out") || fail "salsa-dev testenv cert printed no sha256: $out"
  [[ $CERT_SHA256 =~ ^[0-9a-f]{64}$ ]] || fail "salsa-dev testenv cert's sha256 is '$CERT_SHA256'"
  [[ $(pem_sha256 "$CERT_FILE") == "$CERT_SHA256" ]] || fail "$CERT_FILE's first certificate isn't sha256 $CERT_SHA256"
}

lan_resolve() { # PORT ADDR
  mkdir -p "$W/curlhome"
  printf 'resolve = "%s:%s:%s"\n' "$LAN_HOST" "$1" "$2" >"$W/curlhome/.curlrc"
  export CURL_HOME=$W/curlhome
  RESOLVE="$LAN_HOST:$1:$2"
}

fake_oidc() { # FILE [TOML]
  [[ -f $W/oidc-secret ]] || (umask 077 && printf 'test-secret\n' >"$W/oidc-secret")
  {
    printf '[oidc]\nissuer = "https://127.0.0.1:9/dex"\nclient_id = "salsa"\nclient_secret_file = "%s"\n' \
      "$W/oidc-secret"
    if [[ -n ${2:-} ]]; then printf '\n%s\n' "$2"; fi
  } >"$1"
}

serve_at() { # LISTEN CONFIG [SERVE ARGS...]
  local listen=$1 cfg=$2
  shift 2
  [[ -n $PUBLIC ]] || fail "serve_at needs PUBLIC"
  mkdir -p "$STATE"
  SALSA_STATE=$STATE
  : >"$STATE/stdout"
  : >"$STATE/stderr"
  salsa_exec "$listen" # on the sockets held_port holds for its port
  "${SALSA_EXEC[@]}" "$SALSA_BIN" serve --listen "$listen" --public-url "$PUBLIC" --state-dir "$STATE" \
    --web-root "$REPO_ROOT/web/dist" --config "$cfg" "$@" >"$STATE/stdout" 2>"$STATE/stderr" &
  SALSA_PID=$!
  _await_startup "login mode on $listen"
  SWP="wss://${PUBLIC#https://}/swp"
}

serve_rc() { # NAME ARGS...
  local name=$1
  shift
  RC=0
  timeout 10 "$SALSA_BIN" serve --state-dir "$W/st-$name" --web-root "$REPO_ROOT/web/dist" "$@" \
    >"$W/$name.out" 2>"$W/$name.err" </dev/null || RC=$?
  if grep -q '"event":"listening"' "$W/$name.out"; then fail "$name: salsa serve started: $(cat "$W/$name.out")"; fi
}

want_err() { # NAME STATUS TEXT
  [[ $RC == "$2" ]] || fail "$1: salsa serve exited $RC, want $2. stderr: $(tail -c 600 "$W/$1.err")"
  grep -qF -- "$3" "$W/$1.err" || fail "$1: stderr doesn't mention '$3': $(tail -c 600 "$W/$1.err")"
}

served_sha256() { # ADDR PORT SNI
  python3 -I - "$@" <<'PY'
import hashlib
import socket
import ssl
import sys

addr, port, sni = sys.argv[1], int(sys.argv[2]), sys.argv[3]
ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
ctx.check_hostname = False
ctx.verify_mode = ssl.CERT_NONE
with socket.create_connection((addr, port), timeout=5) as raw, ctx.wrap_socket(raw, server_hostname=sni) as tls:
    print(hashlib.sha256(tls.getpeercert(binary_form=True)).hexdigest())
PY
}

pem_sha256() { # FILE
  python3 -I - "$1" <<'PY'
import hashlib
import ssl
import sys

text = open(sys.argv[1]).read()
begin, end = "-----BEGIN CERTIFICATE-----", "-----END CERTIFICATE-----"
start = text.index(begin)
pem = text[start : text.index(end, start) + len(end)] + "\n"
print(hashlib.sha256(ssl.PEM_cert_to_DER_cert(pem)).hexdigest())
PY
}
