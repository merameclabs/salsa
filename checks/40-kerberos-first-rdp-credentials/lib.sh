# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 40's helpers, on top of gate 39's (which sit on 38's to 24's: rdp testenvs, `rdp_toml`,
# `secret`, `secret_for`, `desktop`, `hold_desktop`, `probe_done`, `dev_stats`, `keep_awake`,
# `tree_role`, `log_has`, `wait_for`, `free_port`, `cli`, `want_rc`, the agent API's `api`):
#
#   new_pw NAME                     writes a fresh random password to $W/NAME.pw (0600) and sets
#                                   NAME_PW to it; prints nothing
#   kdc_start NAME [ARGS...]        starts `salsa-dev testenv kdc --json ARGS` (--account N=FILE);
#                                   sets NAME_REALM NAME_KDC (tcp://…) NAME_KDC_PORT NAME_PROXY
#                                   (https://localhost:Q/KdcProxy) NAME_PROXY_CERT NAME_KRB5_CONF
#                                   NAME_LOG (kdc.log) NAME_PROXY_LOG NAME_KDC_PID NAME_PID (the
#                                   testenv's) and NAME_OUT (its JSON's file)
#   krb_rdp_toml NAME PORT CERT LINE...   a [[target]] of kind rdp on localhost:PORT pinned to CERT,
#                                   with each LINE (a TOML `key = value`) after it
#   sid_of NAME                     the session id hold_desktop NAME set (NAME_SID)
#   count_in FILE TEXT              how many lines of FILE hold TEXT (fixed string)
#   no_session_left                 true when salsa serve has no adapter, frame or encode child
#   cleanup40                       the EXIT trap: the KDC testenvs, then gate 38's cleanup
source "$REPO_ROOT/checks/39-display-control-and-hidpi/lib.sh"

KDC_ENVS=()

new_pw() { # NAME
  local pw
  pw=$(head -c 18 /dev/urandom | base64 | tr '+/' 'xy')
  (umask 077 && printf '%s\n' "$pw" >"$W/$1.pw")
  printf -v "${1}_PW" '%s' "$pw"
}

kdc_start() { # NAME [ARGS...]
  local name=$1 out i pid
  shift
  out=$(mktemp "$W/kdc-$name.XXXXXX")
  "$DEV" testenv kdc --json "$@" >"$out" 2>"$out.err" &
  pid=$!
  KDC_ENVS+=("$pid")
  for ((i = 0; i < 2000; i++)); do # up to 20 s: the database, the KDC and the proxy
    jq -e .proxy "$out" >/dev/null 2>&1 && break
    if ! alive "$pid"; then
      tail -n 20 "$out.err" >&2
      fail "salsa-dev testenv kdc $* exited early"
    fi
    sleep 0.01
  done
  jq -e '.realm == "SALSA.TEST" and (.kdc | startswith("tcp://127.0.0.1:")) and .kdc_port
      and (.proxy | test("^https://localhost:[0-9]+/KdcProxy$")) and (.proxy_cert_sha256 | test("^[0-9a-f]{64}$"))
      and .keytab and .krb5_conf and .spn == "TERMSRV/localhost" and .kdc_pid and .log_file and .proxy_log' \
    "$out" >/dev/null 2>&1 || fail "salsa-dev testenv kdc printed no complete JSON within 20 s: $(head -c 600 "$out")"
  printf -v "${name}_REALM" '%s' "$(jq -r .realm "$out")"
  printf -v "${name}_KDC" '%s' "$(jq -r .kdc "$out")"
  printf -v "${name}_KDC_PORT" '%s' "$(jq -r .kdc_port "$out")"
  printf -v "${name}_PROXY" '%s' "$(jq -r .proxy "$out")"
  printf -v "${name}_PROXY_CERT" '%s' "$(jq -r .proxy_cert_sha256 "$out")"
  printf -v "${name}_KRB5_CONF" '%s' "$(jq -r .krb5_conf "$out")"
  printf -v "${name}_LOG" '%s' "$(jq -r .log_file "$out")"
  printf -v "${name}_PROXY_LOG" '%s' "$(jq -r .proxy_log "$out")"
  printf -v "${name}_KDC_PID" '%s' "$(jq -r .kdc_pid "$out")"
  printf -v "${name}_PID" '%s' "$pid"
  printf -v "${name}_OUT" '%s' "$out"
}

krb_rdp_toml() { # NAME PORT CERT LINE...
  printf '[[target]]\nname = "%s"\nkind = "rdp"\nhost = "localhost"\nport = %s\ncert_sha256 = "%s"\n' "$1" "$2" "$3"
  shift 3
  local line
  for line in "$@"; do printf '%s\n' "$line"; done
  printf '\n'
}

sid_of() { # NAME
  local v="${1}_SID"
  printf '%s' "${!v}"
}

count_in() { # FILE TEXT
  grep -cF -- "$2" "$1" 2>/dev/null || true
}

no_session_left() { [[ -z $(tree_role adapter) && -z $(tree_role frame) && -z $(tree_role encode) ]]; }

cleanup40() {
  local p
  for p in "${KDC_ENVS[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  for p in "${KDC_ENVS[@]}"; do wait "$p" 2>/dev/null || true; done
  cleanup38
}
