# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 01 helpers, also used by later gates: a throwaway sshd from `salsa-dev testenv sshd`,
# and a salsa.toml that points at it.
#
#   sshd_start [ARGS...]             sets SSHD_PID SSHD_PORT SSHD_USER SSHD_HOSTKEY SSHD_LOG, and
#                                    SSHD_DIR SSHD_HOST_CA SSHD_CA_KEYS SSHD_PRINCIPALS
#                                    SSHD_AUTH_LOG; ARGS go to `salsa-dev testenv sshd` (gate 06:
#                                    --max-sessions N)
#   sshd_allow NAME...               lists NAME/$SSHD_USER in the sshd's principals file: sessions
#                                    on the target NAME may log in. sshd reads the file at
#                                    each login
#   sshd_trust STATE                 the sshd trusts the user CA of the server whose state directory
#                                    is STATE (STATE/keys/ssh-user-ca.pub). A no-op when no
#                                    test sshd runs. gate 00's salsa_start and gate 10's
#                                    _await_startup call it
#   write_config PATH HOST_KEY_PIN   writes a config with one target, dev-ssh, and allows it
#   cleanup                          stops salsa serve and the sshd (use it as the EXIT trap)
#   environ_pids NAME=VALUE          the pids whose environment holds NAME=VALUE, read by one grep:
#                                    a process per pid took seconds on a busy machine
#   closed_port VAR                  sets VAR to a port on 127.0.0.1 that refuses every connection
#                                    while this shell lives (gates 05, 09, 10, 11, 19, 24 and 40)
source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"
DEV=${SALSA_DEV_BIN:-$REPO_ROOT/target/release/salsa-dev}

sshd_start() {
  local out i
  [[ -x $DEV ]] || fail "$DEV is missing (gate 00's build.release check builds it)"
  out=$(mktemp "${GATE_TMP:-/tmp}/testenv.XXXXXX")
  "$DEV" testenv sshd --json "$@" >"$out" 2>"$out.err" &
  SSHD_PID=$!
  for ((i = 0; i < 1000; i++)); do # up to 10 s
    jq -e .port "$out" >/dev/null 2>&1 && break
    if ! alive "$SSHD_PID"; then
      tail -n 20 "$out.err" >&2
      SSHD_PID=""
      fail "salsa-dev testenv sshd exited early"
    fi
    sleep 0.01
  done
  jq -e .port "$out" >/dev/null 2>&1 || fail "salsa-dev testenv sshd printed no JSON within 10 s"
  SSHD_PORT=$(jq -r .port "$out")
  SSHD_USER=$(jq -r .user "$out")
  SSHD_HOSTKEY=$(jq -r .host_key_sha256 "$out")
  SSHD_LOG=$(jq -r .log_file "$out")
  SSHD_DIR=$(jq -r .dir "$out")
  SSHD_HOST_CA=$(jq -r '.host_ca // empty' "$out")
  SSHD_CA_KEYS=$(jq -r .user_ca_keys "$out")
  SSHD_PRINCIPALS=$(jq -r .principals "$out")
  SSHD_AUTH_LOG=$(jq -r .auth_log "$out")
}

sshd_allow() { # NAME...
  local t
  [[ -n ${SSHD_PRINCIPALS:-} ]] || fail "sshd_allow needs a test sshd (sshd_start)"
  for t in "$@"; do
    grep -qxF "$t/$SSHD_USER" "$SSHD_PRINCIPALS" 2>/dev/null || printf '%s/%s\n' "$t" "$SSHD_USER" >>"$SSHD_PRINCIPALS"
  done
}

sshd_trust() { # STATE
  local pub=$1/keys/ssh-user-ca.pub
  [[ -n ${SSHD_PID:-} && -n ${SSHD_CA_KEYS:-} ]] || return 0
  [[ -f $pub ]] || fail "$pub is missing: salsa serve makes its user CA before it listens"
  grep -qxF "$(cat "$pub")" "$SSHD_CA_KEYS" 2>/dev/null || cat "$pub" >>"$SSHD_CA_KEYS"
}

sshd_stop() {
  [[ -n ${SSHD_PID:-} ]] || return 0
  kill -TERM "$SSHD_PID" 2>/dev/null || true
  wait "$SSHD_PID" 2>/dev/null || true
  SSHD_PID=""
}

write_config() {
  sshd_allow dev-ssh
  cat >"$1" <<EOF
[[target]]
name = "dev-ssh"
kind = "ssh"
host = "127.0.0.1"
port = $SSHD_PORT
user = "$SSHD_USER"
host_key_sha256 = "$2"
EOF
}

environ_pids() {
  local f
  for f in $(grep -lzxF -- "$1" /proc/[0-9]*/environ 2>/dev/null || true); do
    f=${f#/proc/}
    echo "${f%/environ}"
  done
}

cleanup() {
  salsa_stop || true
  sshd_stop
}

# closed_port VAR: sets VAR to a TCP port on 127.0.0.1 that refuses every connection and that no
# other process can take while this shell lives: a socket bound and never listening, held by a
# process that exits with the shell. (A port from free_port is free only when it is read: the gate
# runs checks side by side, and another may bind it before the check connects.)
closed_port() {
  local file
  file=$(mktemp)
  python3 -I -c '
import os, socket, sys, time
s = socket.socket()
s.bind(("127.0.0.1", 0))
with open(sys.argv[1] + ".tmp", "w") as f:
    f.write(str(s.getsockname()[1]))
os.replace(sys.argv[1] + ".tmp", sys.argv[1])
while True:
    try:
        os.kill(int(sys.argv[2]), 0)
    except ProcessLookupError:
        sys.exit(0)
    time.sleep(0.5)
' "$file.port" "$$" >/dev/null 2>&1 &
  local i
  for i in $(seq 1 100); do
    [[ -s $file.port ]] && break
    sleep 0.05
  done
  [[ -s $file.port ]] || { echo "closed_port: no port" >&2; return 1; }
  printf -v "$1" '%s' "$(cat "$file.port")"
  rm -f "$file" "$file.port"
}
