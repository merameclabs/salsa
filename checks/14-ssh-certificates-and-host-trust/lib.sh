# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 14's helpers, on top of gate 13's (which bring gates 11, 10, 01 and 00's): more test sshds
# and their trust files, servers on them, the certificates the sshds recorded, and log lines.
#
#   C14                       this directory
#   sshd_up NAME [ARGS...]    another `salsa-dev testenv sshd --json ARGS…`; its JSON in
#                             $W/NAME.sshd.json. cleanup14 stops it
#   sj NAME FIELD             a field of sshd NAME's JSON: port, user, host_key_sha256, host_ca,
#                             user_ca_keys, principals, auth_log, log_file, pid or dir
#   allow NAME TARGET...      lists TARGET/USER in sshd NAME's principals file
#   trust NAME STATE          sshd NAME trusts the user CA in STATE/keys/ssh-user-ca.pub
#   ttable TARGET SSHD TRUST [HOST]   a [[target]] table for sshd SSHD's port. TRUST is pin, ca, or
#                             a whole line such as 'host_key_sha256 = "…"'. HOST defaults to 127.0.0.1
#   devserve STATE CONFIG     salsa serve --dev with --state-dir STATE (gate 10's dev_start); sets
#                             URL, AF (its dev-agent.json), CA, SWP and LOG_FILE
#   rest NAME METHOD PATH [BODY]   one agent API request ($URL/api/v1PATH) with fresh DPoP headers
#                             from AF; the body in $W/NAME.body, the status in HTTP_STATUS
#   ca_fp STATE               the user CA's fingerprint, from `salsa ca show --json`
#   certs_of AUTH_LOG OUT     the distinct certificates an auth log holds, oldest first, one
#                             `ALGO BASE64` per line, into OUT
#   cert_info CERT            `ssh-keygen -L` of one certificate line, as JSON (certinfo.py)
#   loglines MESSAGE [FILE]   the lines of FILE (default LOG_FILE) whose message is MESSAGE, as
#                             JSON lines with their time `t` and fields (loglines.py)
#   until_ok SECONDS CMD...   retries CMD every 0.1 s until it succeeds
#   regex_quote TEXT          TEXT as a regex that matches it literally
#   sshd_lines NAME           how many lines sshd NAME's log has, for a later `sshd_since`
#   sshd_since NAME N         sshd NAME's log after its first N lines
#   cleanup14                 the EXIT trap: the servers, the IdP and every sshd
source "$REPO_ROOT/checks/13-service-principals-and-dpop/lib.sh"

C14=$REPO_ROOT/checks/14-ssh-certificates-and-host-trust
SSHDS=()
WRONG_PIN="SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"

sshd_up() { # NAME [ARGS...]
  local name=$1 out i pid
  shift
  out=$W/$name.sshd.json
  "$DEV" testenv sshd --json "$@" >"$out" 2>"$out.err" &
  pid=$!
  SSHDS+=("$pid")
  for ((i = 0; i < 1000; i++)); do # up to 10 s
    jq -e .port "$out" >/dev/null 2>&1 && return 0
    if ! alive "$pid"; then
      tail -n 20 "$out.err" >&2
      fail "salsa-dev testenv sshd ($name) exited early"
    fi
    sleep 0.01
  done
  fail "salsa-dev testenv sshd ($name) printed no JSON within 10 s"
}

sj() { # NAME FIELD
  jq -r --arg f "$2" '.[$f] // empty' "$W/$1.sshd.json"
}

allow() { # NAME TARGET...
  local name=$1 user file t
  shift
  user=$(sj "$name" user)
  file=$(sj "$name" principals)
  [[ -n $file ]] || fail "sshd $name has no principals file"
  for t in "$@"; do
    grep -qxF "$t/$user" "$file" 2>/dev/null || printf '%s/%s\n' "$t" "$user" >>"$file"
  done
}

trust() { # NAME STATE
  local file pub
  file=$(sj "$1" user_ca_keys)
  pub=$2/keys/ssh-user-ca.pub
  [[ -n $file ]] || fail "sshd $1 has no user_ca_keys file"
  [[ -f $pub ]] || fail "$pub is missing: the server should have made its user CA before it listened"
  grep -qxF "$(cat "$pub")" "$file" 2>/dev/null || cat "$pub" >>"$file"
}

ttable() { # TARGET SSHD TRUST [HOST]
  local trust_line
  case $3 in
    pin) trust_line="host_key_sha256 = \"$(sj "$2" host_key_sha256)\"" ;;
    ca) trust_line="host_ca = \"$(sj "$2" host_ca)\"" ;;
    *) trust_line=$3 ;;
  esac
  printf '[[target]]\nname = "%s"\nkind = "ssh"\nhost = "%s"\nport = %s\nuser = "%s"\n%s\n\n' \
    "$1" "${4:-127.0.0.1}" "$(sj "$2" port)" "$(sj "$2" user)" "$trust_line"
}

devserve() { # STATE CONFIG
  STATE=$1
  dev_start "$2"
  URL=$SALSA_URL
  BASE=$SALSA_URL
  AF=$STATE/dev-agent.json
  CA=$STATE/tls/cert.pem
  [[ -f $AF ]] || fail "salsa serve --dev wrote no $AF"
}

rest() { # NAME METHOD PATH [BODY]
  local name=$1 m=$2 p=$3
  hdrs "$name.h" "$AF" "$m" "$URL/api/v1$p"
  if (($# > 3)); then
    call "$name" "$m" "$URL/api/v1$p" "$H" -H 'Content-Type: application/json' --data-binary "$4"
  else
    call "$name" "$m" "$URL/api/v1$p" "$H"
  fi
}

ca_fp() { # STATE
  "$SALSA_BIN" ca show --json --state-dir "$1" </dev/null | jq -er .fingerprint ||
    fail "salsa ca show --json --state-dir $1 failed"
}

certs_of() { # AUTH_LOG OUT
  awk '$1 == "publickey" && $2 ~ /-cert-v01@openssh\.com$/ && !seen[$3]++ { print $2, $3 }' "$1" >"$2"
}

cert_info() { # CERT
  python3 -I "$C14/certinfo.py" "$1" || fail "ssh-keygen -L couldn't read the certificate ${1:0:60}…"
}

loglines() { # MESSAGE [FILE]
  python3 -I "$C14/loglines.py" "${2:-${LOG_FILE:?}}" "$1"
}

until_ok() { # SECONDS CMD...
  local t0 ms=$(($1 * 1000))
  shift
  t0=$(mono_ms)
  until "$@"; do
    (($(mono_since "$t0") < ms)) || return 1
    sleep 0.1
  done
}

regex_quote() { python3 -I -c 'import re, sys; print(re.escape(sys.argv[1]))' "$1"; }

sshd_lines() { wc -l <"$(sj "$1" log_file)"; }

sshd_since() { # NAME N
  tail -n +"$(($2 + 1))" "$(sj "$1" log_file)"
}

cleanup14() {
  local p
  salsa_stop || true
  idp_stop
  sshd_stop
  for p in "${SSHDS[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  for p in "${SSHDS[@]}"; do wait "$p" 2>/dev/null || true; done
}
