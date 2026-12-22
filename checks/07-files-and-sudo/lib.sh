# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 07 helpers, on top of gate 06's (env06, open_session, run_job, write_job, …) and gate
# 05's (jobs_env, api, expect, envelope, cli, want_rc, wait_for, ms_since, adapters_are,
# job_procs, target_kill, jobs_cleanup, and W, RESP, SPOOL, TARGET_HOME):
#
#   fs_env                like jobs_env (no sudo config: the file checks need none),
#                         and sets FS, a fresh directory for files
#   sudo_env [MODE]       starts a test sshd and a salsa serve whose targets are:
#                           dev-ssh         sudo_path = the fake sudo (fake-sudo.sh)
#                           dev-ssh-other   the same sshd and fake sudo, under another name
#                           dev-ssh-nosudo  the same sshd, with sudo_path = /nonexistent/sudo
#                         and whose vault (`salsa secret set` into its state
#                         directory, after it started) holds:
#                           dev-sudo    24 random characters, the fake's password; for dev-ssh
#                           wrong-sudo  another value, for dev-ssh
#                           other-sudo  for dev-ssh-other only
#                         The fake sudo's mode is MODE (default password). Sets FS (a fresh
#                         directory for files), FAKE_DIR ($TARGET_HOME/.fake-sudo) and
#                         SECRET_FILE (dev-sudo's value and a newline). The secret is never an
#                         argument of any command, because the fake sudo scans /proc for it:
#                         printf (a bash builtin) writes it, `salsa secret set` reads it on
#                         stdin, and grep reads it with -f.
#   fake_mode MODE        sets the fake sudo's mode (see fake-sudo.sh)
#   fake_pid JOB          the fake sudo's pid for JOB (the job's pid file: sudo execs in place)
#   fake_events PID       the fake sudo's log events for PID, one per line ("prompt", "match", …)
#   fake_argv PID         sets ARGV to the arguments of the fake sudo call PID
#   fs_read BODY          POST /sessions/$H/fs/read, at most 60 s; RESP and HTTP_STATUS as api
#   fs_write BODY         POST /sessions/$H/fs/write, likewise. BODY "@FILE" sends a file
#   cli_in NAME FILE ARGS...   like cli, with FILE as the CLI's stdin
#   sha FILE              the file's sha256, lowercase hex
#   no_temps DIR          fails if DIR holds a write's temporary file (.*.salsa-*)
#   fs_cleanup            gives the owner back every permission under $FS (for the EXIT trap)
source "$REPO_ROOT/checks/06-interactive-jobs/lib.sh"

FAKE_SUDO=$REPO_ROOT/checks/07-files-and-sudo/fake-sudo.sh
FS=""

fs_env() {
  jobs_env
  FS=$(mktemp -d "${GATE_TMP:-/tmp}/phase07-fs.XXXXXX")
}

sudo_env() { # [MODE]
  sshd_start
  TARGET_HOME=$SSHD_DIR/home
  SPOOL=$TARGET_HOME/.salsa/jobs
  FAKE_DIR=$TARGET_HOME/.fake-sudo
  FS=$(mktemp -d "${GATE_TMP:-/tmp}/phase07-fs.XXXXXX")
  mkdir -p "$FAKE_DIR"
  SECRET_FILE=$W/secret
  local secret
  secret=$(head -c 18 /dev/urandom | base64 | tr '+/' 'xy')
  [[ ${#secret} == 24 ]] || fail "the random secret is ${#secret} characters, not 24"
  printf '%s\n' "$secret" >"$SECRET_FILE"
  printf '%s\n' "$secret" >"$FAKE_DIR/password"
  printf '%s\n' "${1:-password}" >"$FAKE_DIR/mode"
  {
    target_toml dev-ssh "$SSHD_PORT" "$SSHD_HOSTKEY"
    printf 'sudo_path = "%s"\n\n' "$FAKE_SUDO"
    target_toml dev-ssh-other "$SSHD_PORT" "$SSHD_HOSTKEY"
    printf 'sudo_path = "%s"\n\n' "$FAKE_SUDO"
    target_toml dev-ssh-nosudo "$SSHD_PORT" "$SSHD_HOSTKEY"
    printf 'sudo_path = "/nonexistent/sudo"\n\n'
  } >"$W/salsa.toml"
  salsa_start --config "$W/salsa.toml"
  # The secrets live in the vault, which the keys process reads at each request.
  _vault_set dev-sudo dev-ssh "$secret"
  _vault_set wrong-sudo dev-ssh wrong-password-0123
  _vault_set other-sudo dev-ssh-other other-password-0123
  serve_env
}

# _vault_set NAME TARGET VALUE: `salsa secret set` with the value on stdin, through printf.
_vault_set() {
  printf '%s\n' "$3" | "$SALSA_BIN" secret set "$1" --target "$2" --state-dir "$SALSA_STATE" \
    >"$W/vault-$1.out" 2>"$W/vault-$1.err" || fail "salsa secret set $1 failed: $(cat "$W/vault-$1.err")"
}

fake_mode() { printf '%s\n' "$1" >"$FAKE_DIR/mode"; }

fake_pid() { # JOB
  local p
  p=$(cat "$SPOOL/$1/pid" 2>/dev/null) || fail "job $1 has no pid file"
  echo "$p"
}

fake_events() { # PID
  { grep "^$1 " "$FAKE_DIR/log" 2>/dev/null || true; } | cut -d' ' -f2-
}

fake_argv() { # PID
  [[ -f $FAKE_DIR/$1.argv ]] || fail "the fake sudo recorded no arguments for pid $1"
  mapfile -d '' -t ARGV <"$FAKE_DIR/$1.argv"
}

_fs_call() { # OP BODY
  auth_headers POST "$API/sessions/$H/fs/$1"
  local args=(-sS -k -m 60 -o "$RESP" -w '%{http_code}' -X POST -H "@$W/auth.h"
    -H 'Content-Type: application/json' --data-binary "$2")
  LAST="POST /sessions/$H/fs/$1 $(head -c 200 <<<"$2")"
  HTTP_STATUS=$(curl "${args[@]}" "$API/sessions/$H/fs/$1") || fail "curl $LAST failed (or took over 60 s)"
}
fs_read() { _fs_call read "$1"; }
fs_write() { _fs_call write "$1"; }

cli_in() { # NAME FILE ARGS...
  local name=$1 input=$2
  shift 2
  RC=0
  "$SALSA_BIN" "$@" >"$W/$name.out" 2>"$W/$name.err" <"$input" || RC=$?
}

sha() { sha256sum "$1" | cut -d' ' -f1; }

no_temps() { # DIR
  local left
  left=$(find "$1" -name '.*.salsa-*' 2>/dev/null)
  [[ -z $left ]] || fail "a write left temporary files behind: $left"
}

fs_cleanup() {
  if [[ -n $FS && -d $FS ]]; then chmod -R u+rwx "$FS" 2>/dev/null || true; fi
}
