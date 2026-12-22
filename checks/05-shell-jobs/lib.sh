# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 05 helpers: a test sshd, a `salsa serve --dev` configured for it, the REST API through
# curl, and the CLI.
#
#   jobs_env [TOML]           starts both, with TOML (a [jobs] table, say) at the top of the
#                             config; sets TARGET_HOME SPOOL API AGENT_FILE and exports
#                             SALSA_STATE_DIR
#   serve_env                 after salsa_start: points API, AGENT_FILE (--dev's dev-agent.json)
#                             and the CLI at that server
#   cli NAME ARGS...          runs the CLI; stdout in $W/NAME.out, stderr in $W/NAME.err, status RC
#   auth_headers METHOD URL [FILE]   one request's DPoP headers (a new token and a fresh proof,
#                             from `salsa-dev agent headers` with AGENT_FILE) in FILE
#                             (default $W/auth.h), for curl's -H @FILE; the token is added to
#                             $W/tokens
#   api METHOD PATH [BODY]    calls $API$PATH with fresh auth headers; the body goes to $RESP and
#                             the status to HTTP_STATUS. BODY "@FILE" sends a file. AUTH=none or
#                             AUTH="Bearer …", and ORIGIN=…, change the headers. API_MS is the
#                             request's own time, as curl measured it: not the making of its
#                             headers, which starts salsa-dev and asks salsa serve for a token
#   expect STATUS [CODE RETRYABLE]   the last api call's status, and its error envelope
#   adapters                  how many adapter processes salsa serve has
#   wait_for SECONDS CMD...   retries CMD every 0.1 s until it succeeds, for SECONDS of the
#                             machine's own clock (mono_ms)
#   job_procs JOB / job_leader JOB / stat_field PID N   a job's processes on the target
#   target_kill               stops and kills every process the test sshd started (jobs included)
#   jobs_cleanup              the EXIT trap: target_kill, then salsa serve and sshd
source "$REPO_ROOT/checks/01-ssh-terminal/lib.sh"

WRONG_PIN="SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
W=$(mktemp -d "${GATE_TMP:-/tmp}/phase05.XXXXXX")
RESP=$W/response
TARGET_HOME=""

# A target table on the test sshd, with no key: its sessions log in with certificates, and the
# sshd lists its principal.
target_toml() { # NAME PORT PIN
  sshd_allow "$1"
  printf '[[target]]\nname = "%s"\nkind = "ssh"\nhost = "127.0.0.1"\nport = %s\nuser = "%s"\nhost_key_sha256 = "%s"\n\n' \
    "$1" "$2" "$SSHD_USER" "$3"
}

jobs_env() { # [TOML]
  sshd_start
  TARGET_HOME=$SSHD_DIR/home
  SPOOL=$TARGET_HOME/.salsa/jobs
  {
    if [[ -n ${1:-} ]]; then printf '%s\n\n' "$1"; fi
    target_toml dev-ssh "$SSHD_PORT" "$SSHD_HOSTKEY"
    target_toml dev-ssh-badpin "$SSHD_PORT" "$WRONG_PIN"
    target_toml closed-port "$(free_port)" "$SSHD_HOSTKEY"
  } >"$W/salsa.toml"
  salsa_start --config "$W/salsa.toml"
  serve_env
}

serve_env() {
  export SALSA_STATE_DIR=$SALSA_STATE
  API=$SALSA_URL/api/v1
  AGENT_FILE=$SALSA_STATE/dev-agent.json
  [[ -f $AGENT_FILE ]] || fail "salsa serve wrote no $AGENT_FILE"
}

auth_headers() { # METHOD URL [FILE]
  local f=${3:-$W/auth.h}
  "$DEV" agent headers --agent-file "$AGENT_FILE" --method "$1" --url "$2" >"$f" ||
    fail "salsa-dev agent headers failed for $1 $2"
  sed -n 's/^Authorization: DPoP //p' "$f" | tr -d '\r' >>"$W/tokens"
}

cli() { # NAME ARGS...
  local name=$1
  shift
  RC=0
  "$SALSA_BIN" "$@" >"$W/$name.out" 2>"$W/$name.err" </dev/null || RC=$?
}

# Fails unless the last `cli NAME` exited with STATUS.
want_rc() { # NAME STATUS
  [[ $RC == "$2" ]] || fail "salsa ($1) exited $RC, want $2. stdout: $(head -c 400 "$W/$1.out"); stderr: $(head -c 400 "$W/$1.err")"
}

api() { # METHOD PATH [BODY]
  local args=(-sS -k -o "$RESP" -w '%{http_code} %{time_total}' -X "$1") answer secs
  LAST="$1 $2"
  case ${AUTH:-token} in
    token)
      auth_headers "$1" "$API$2"
      args+=(-H "@$W/auth.h")
      ;;
    none) ;;
    *) args+=(-H "Authorization: $AUTH") ;;
  esac
  if [[ -n ${ORIGIN:-} ]]; then args+=(-H "Origin: $ORIGIN"); fi
  if [[ $# -ge 3 ]]; then args+=(-H 'Content-Type: application/json' --data-binary "$3"); fi
  answer=$(curl "${args[@]}" "$API$2") || fail "curl $LAST failed"
  read -r HTTP_STATUS secs <<<"$answer"
  API_MS=$(awk -v s="$secs" 'BEGIN { printf "%d", s * 1000 }')
}

envelope() { # CODE RETRYABLE
  jq -e --arg c "$1" --argjson r "$2" '(keys == ["error"]) and (.error | keys == ["code", "message", "retryable"])
    and .error.code == $c and .error.retryable == $r and (.error.message | type == "string" and length > 0)' \
    "$RESP" >/dev/null || fail "$LAST: want the error envelope with code $1 and retryable $2, got: $(head -c 400 "$RESP")"
}

expect() { # STATUS [CODE RETRYABLE]
  [[ $HTTP_STATUS == "$1" ]] || fail "$LAST: HTTP $HTTP_STATUS, want $1: $(head -c 400 "$RESP")"
  if [[ $# -ge 3 ]]; then envelope "$2" "$3"; fi
}

adapters() { { pgrep -P "$SALSA_PID" -f 'salsa adapter' || true; } | wc -l; }
adapters_are() { [[ $(adapters) == "$1" ]]; }

# The seconds are the machine's (gate 00's mono_ms), in whole seconds as they always were: a
# step of the wall clock neither ends the wait early nor holds it.
wait_for() { # SECONDS CMD...
  local deadline=$(($(mono_ms) / 1000 + $1))
  shift
  until "$@"; do
    (($(mono_ms) / 1000 <= deadline)) || return 1
    sleep 0.1
  done
}

job_procs() { environ_pids "SALSA_JOB=$1"; } # JOB: the pids whose environment holds SALSA_JOB=JOB

stat_field() { # PID N: field N after the command name (1 state, 2 ppid, 3 pgrp, 4 session)
  sed -E 's/^.*\) //' "/proc/$1/stat" 2>/dev/null | cut -d' ' -f"$2"
}

job_leader() { # JOB: the job's process that leads its own session
  local p
  for p in $(job_procs "$1"); do
    if [[ $(stat_field "$p" 4) == "$p" ]]; then
      echo "$p"
      return 0
    fi
  done
  return 1
}

no_job_procs() { [[ -z $(job_procs "$1") ]]; }

# Every process the test sshd started has HOME=$TARGET_HOME (its forced command sets it). They are
# stopped first, so no wrapper can record an exit status while the others die.
target_kill() {
  [[ -n $TARGET_HOME ]] || return 0
  local pids
  mapfile -t pids < <(environ_pids "HOME=$TARGET_HOME")
  if ((${#pids[@]} > 0)); then
    kill -STOP "${pids[@]}" 2>/dev/null || true
    kill -KILL "${pids[@]}" 2>/dev/null || true
  fi
}

jobs_cleanup() {
  target_kill
  cleanup
}
