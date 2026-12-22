# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 06 helpers, on top of gate 05's (jobs_env, serve_env, target_toml, api, expect, envelope,
# cli, want_rc, wait_for, ms_since, adapters_are, job_procs, job_leader, stat_field, target_kill,
# jobs_cleanup, and W, RESP, SPOOL, TARGET_HOME):
#
#   env06 SSHD_MAX DEV_MAX [MISCONF_MAX]
#                             like jobs_env, but the test sshd allows SSHD_MAX sessions per
#                             connection ("" for OpenSSH's default, 10), dev-ssh has max_sessions
#                             DEV_MAX ("" for the default), and with MISCONF_MAX there is also
#                             dev-ssh-misconf, the same sshd with max_sessions MISCONF_MAX. The
#                             config ends with $ENV06_TOML, whole tables (such as [limits])
#   open_session [BODY]       POST /sessions (default {"target":"dev-ssh"}), expecting 201; sets H
#   run_job BODY              shell_run on $H, expecting 201; sets J and ST (its status)
#   write_job BODY [JOB]      shell_write on $H's job JOB (default $J), expecting 200
#   screen_until SECONDS JQ   polls $J's screen (view: screen, yield_ms 0) until the jq filter JQ
#                             holds for the result in $RESP; a failure prints job_diag first
#   job_diag [JOB]            for a failure's log: what the target holds of job JOB (default $J),
#                             and the state of every process the test sshd started
#   tty_leader JOB            the job's process that leads its own session and has a controlling
#                             terminal: the command, on the job's pty
#   FIXTURE, FIXTURE_CMD      the fixture TUI, and a shell_run cmd that starts it
source "$REPO_ROOT/checks/05-shell-jobs/lib.sh"

FIXTURE=$REPO_ROOT/checks/06-interactive-jobs/fixture-tui.sh
FIXTURE_CMD="sh '$FIXTURE'"

env06() { # SSHD_MAX DEV_MAX [MISCONF_MAX]
  if [[ -n $1 ]]; then sshd_start --max-sessions "$1"; else sshd_start; fi
  TARGET_HOME=$SSHD_DIR/home
  SPOOL=$TARGET_HOME/.salsa/jobs
  {
    target_toml dev-ssh "$SSHD_PORT" "$SSHD_HOSTKEY"
    if [[ -n $2 ]]; then printf 'max_sessions = %s\n\n' "$2"; fi
    target_toml dev-ssh-badpin "$SSHD_PORT" "$WRONG_PIN"
    target_toml closed-port "$(free_port)" "$SSHD_HOSTKEY"
    if [[ -n ${3:-} ]]; then
      target_toml dev-ssh-misconf "$SSHD_PORT" "$SSHD_HOSTKEY"
      printf 'max_sessions = %s\n\n' "$3"
    fi
    if [[ -n ${ENV06_TOML:-} ]]; then printf '%s\n' "$ENV06_TOML"; fi
  } >"$W/salsa.toml"
  salsa_start --config "$W/salsa.toml"
  serve_env
}

open_session() { # [BODY]
  local body=${1:-}
  [[ -n $body ]] || body='{"target":"dev-ssh"}'
  api POST /sessions "$body"
  expect 201
  H=$(jq -r .handle "$RESP")
}

run_job() { # BODY
  api POST "/sessions/$H/jobs" "$1"
  expect 201
  J=$(jq -r .job "$RESP")
  ST=$(jq -r .status "$RESP")
}

write_job() { # BODY [JOB]
  api POST "/sessions/$H/jobs/${2:-$J}" "$1"
  expect 200
}

screen_until() { # SECONDS JQ
  local deadline=$(($(mono_ms) + $1 * 1000))
  while :; do
    api POST "/sessions/$H/jobs/$J" '{"view":"screen","yield_ms":0}'
    expect 200
    if jq -e "$2" "$RESP" >/dev/null; then return 0; fi
    if (($(mono_ms) > deadline)); then
      job_diag
      fail "after $1 s, job $J's screen still fails $2: $(jq -c .screen "$RESP")"
    fi
    sleep 0.1
  done
}

# What a stale screen can't say by itself: whether the job's output reached the spool, and what its
# processes are doing. In `ps`'s STAT, T is a stopped process: util-linux `script` stops itself when
# SIGSTOP stops its child, and nothing on the target resumes it. Never fails: it only reports.
job_diag() { # [JOB]
  local j=${1:-$J} d pids
  d=${SPOOL:-}/$j
  {
    echo "job_diag $j at $(date -u +%T.%N): the API's next_offset is $(jq -c .next_offset "$RESP" 2>/dev/null)," \
      "out holds $(wc -c <"$d/out" 2>/dev/null || echo '?') bytes, and the spool has: $(cd "$d" 2>/dev/null && echo *)"
    pids=()
    if [[ -n ${TARGET_HOME:-} ]]; then mapfile -t pids < <(environ_pids "HOME=$TARGET_HOME"); fi
    if ((${#pids[@]} > 0)); then
      ps -o pid,ppid,pgid,sid,tpgid,tty,stat,pcpu,etimes,wchan:32,args -p "$(IFS=,; echo "${pids[*]}")" | cut -c1-220
    else
      echo "no process has HOME=${TARGET_HOME:-}"
    fi
  } >&2 || true
}

tty_leader() { # JOB
  local p
  for p in $(job_procs "$1"); do
    if [[ $(stat_field "$p" 4) == "$p" && $(stat_field "$p" 5) != 0 ]]; then
      echo "$p"
      return 0
    fi
  done
  return 1
}
