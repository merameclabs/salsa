# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 26 helpers, on top of gate 25's (display processes, dev stats, `sandboxed`), which sit on
# gate 24's (testenvs, `x11`, `secret`, desktop probes), 23's and 09's:
#
#   rdp_start NAME [ARGS...]        starts `salsa-dev testenv rdp --json --password-file F ARGS`
#                                   (--size WxH, --user U) with a fresh random password in F; sets
#                                   NAME_PORT NAME_DISPLAY NAME_DIR NAME_PID (the testenv's pid)
#                                   NAME_CERT (its cert_sha256) NAME_USER NAME_LOG (the shadow
#                                   server's log) NAME_PASSWORD (the password) and NAME_OUT (its
#                                   JSON's file, which also gives the shadow server's server_pid)
#   rdp_stop NAME                   SIGTERM to the testenv; true if it exits within 10 s
#   rdp_toml NAME PORT CERT REF [USER]   a [[target]] table of kind rdp on 127.0.0.1:PORT, user
#                                   USER (default salsa), password_ref REF and cert_sha256 CERT,
#                                   logging in with NTLM (auth = "ntlm", an opt-in: the testenv's
#                                   NLA checks a SAM file)
#   secret_for NAME VALUE TARGET... puts VALUE in $SALSA_STATE's vault as NAME, bound to every
#                                   TARGET (gate 24's `secret` binds one); the value goes on stdin
#   xwd_rgb NAME                    the X screen of testenv NAME as `WIDTH HEIGHT SHA256` of its
#                                   RGB bytes (rows top to bottom), from `xwd -root`
#   picture NAME SESSION            salsa frame's picture of SESSION, as `WIDTH HEIGHT SHA256`,
#                                   from the dev stats' video.frame.picture
#   same_picture NAME SESSION       true when the two are equal, and the screen is stable: two xwd
#                                   reads 300 ms apart agree
#   ram_state                       the next salsa_start's state directory, its recordings with
#                                   it, in RAM (TMPDIR): a measure's scratch is on the disk, which
#                                   stalls for seconds while another checkout's build flushes, and
#                                   a recorder whose fdatasync stalls holds the session's acks
#                                   (RECORDER_HOLD), so the host slows down for the disk's sake,
#                                   not salsa frame's. cleanup26 copies the server's stdout and
#                                   stderr to $W/salsa-state/ and removes it
#   cleanup26                       the EXIT trap: gate 25's cleanup, then the rdp testenvs
source "$REPO_ROOT/checks/25-v-gateway-h264/lib.sh"

RDP_ENVS=()
C26="$REPO_ROOT/checks/26-rdp-desktop"

rdp_start() { # NAME [ARGS...]
  local name=$1 out pw i pid
  shift
  out=$(mktemp "$W/rdp-$name.XXXXXX")
  pw=$(head -c 18 /dev/urandom | base64 | tr '+/' 'xy')
  printf '%s\n' "$pw" >"$out.pw"
  "$DEV" testenv rdp --json --password-file "$out.pw" "$@" >"$out" 2>"$out.err" &
  pid=$!
  RDP_ENVS+=("$pid")
  for ((i = 0; i < 2000; i++)); do # up to 20 s: Xvfb, the xterm and the shadow server start one by one
    jq -e .port "$out" >/dev/null 2>&1 && break
    if ! alive "$pid"; then
      tail -n 20 "$out.err" >&2
      fail "salsa-dev testenv rdp $* exited early"
    fi
    sleep 0.01
  done
  jq -e '.port and .display and .cert_sha256 and .user and .dir and .log_file' "$out" >/dev/null 2>&1 ||
    fail "salsa-dev testenv rdp printed no complete JSON within 20 s: $(head -c 400 "$out")"
  jq -e '.cert_sha256 | test("^[0-9a-f]{64}$")' "$out" >/dev/null ||
    fail "testenv rdp's cert_sha256 isn't 64 lowercase hex digits: $(cat "$out")"
  printf -v "${name}_PORT" '%s' "$(jq -r .port "$out")"
  printf -v "${name}_DISPLAY" '%s' "$(jq -r .display "$out")"
  printf -v "${name}_DIR" '%s' "$(jq -r .dir "$out")"
  printf -v "${name}_CERT" '%s' "$(jq -r .cert_sha256 "$out")"
  printf -v "${name}_USER" '%s' "$(jq -r .user "$out")"
  printf -v "${name}_LOG" '%s' "$(jq -r .log_file "$out")"
  printf -v "${name}_PASSWORD" '%s' "$pw"
  printf -v "${name}_PID" '%s' "$pid"
  printf -v "${name}_OUT" '%s' "$out"
}

rdp_stop() { # NAME
  local pid_var="${1}_PID" pid t0
  pid=${!pid_var}
  kill -TERM "$pid" 2>/dev/null || return 0
  t0=$(mono_ms)
  while alive "$pid"; do
    (($(mono_since "$t0") < 10000)) || return 1
    sleep 0.02
  done
  wait "$pid" 2>/dev/null || true
}

rdp_toml() { # NAME PORT CERT REF [USER]
  printf '[[target]]\nname = "%s"\nkind = "rdp"\nhost = "127.0.0.1"\nport = %s\n' "$1" "$2"
  printf 'user = "%s"\npassword_ref = "%s"\ncert_sha256 = "%s"\nauth = "ntlm"\n\n' "${5:-salsa}" "$4" "$3"
}

secret_for() { # NAME VALUE TARGET...
  local name=$1 value=$2 t args=()
  shift 2
  for t in "$@"; do args+=(--target "$t"); done
  printf '%s' "$value" | "$SALSA_BIN" secret set "$name" "${args[@]}" --replace --state-dir "$SALSA_STATE" \
    >/dev/null 2>"$W/secret-$name.err" || fail "salsa secret set $name: $(cat "$W/secret-$name.err")"
}

xwd_rgb() { # NAME
  local display_var="${1}_DISPLAY"
  env -u WAYLAND_DISPLAY -u XDG_SESSION_TYPE -u XAUTHORITY DISPLAY="${!display_var}" \
    xwd -root -silent | python3 -I "$C26/xwd_rgb.py"
}

picture() { # NAME SESSION
  dev_stats "$2" "$W/picture-$1.json" &&
    jq -er '.video.frame.picture | select(. != null) | "\(.width) \(.height) \(.sha256)"' "$W/picture-$1.json"
}

same_picture() { # NAME SESSION
  local a b p
  a=$(xwd_rgb "$1") || return 1
  sleep 0.3
  b=$(xwd_rgb "$1") || return 1
  [[ $a == "$b" ]] || return 1
  p=$(picture "$1" "$2") || return 1
  [[ $p == "$a" ]]
}

ram_state() {
  RAM_STATE=$(mktemp -d "${TMPDIR:-/tmp}/salsa-state.XXXXXX")
  SALSA_STATE=$RAM_STATE
  SALSA_KEEP_STATE=1
}

cleanup26() {
  local p
  for p in "${RDP_ENVS[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  for p in "${RDP_ENVS[@]}"; do wait "$p" 2>/dev/null || true; done
  cleanup25
  if [[ -n ${RAM_STATE:-} ]]; then
    mkdir -p "$W/salsa-state"
    cp "$RAM_STATE/stdout" "$RAM_STATE/stderr" "$W/salsa-state/" 2>/dev/null || true
    rm -rf "$RAM_STATE"
  fi
}
