# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 22 helpers, on top of gate 21's (which bring gates 20, 19, 14, 13, 11, 10, 01 and 00's): a
# person's agents and their kills through the contract's operations, as the page asks them
# (agents22.py: app_list, connector_token_list, agent_kill, agent_lift, and --dev's
# admin_kill_list), the CLI's kills, the jobs' processes on the test sshd, and REST's refusals.
#
#   C22                          this directory
#   a22 ARGS...                  python3 -I agents22.py --base $PUBLIC --ca $CA ARGS…
#   aj NAME ARGS...              a22 ARGS…, its JSON in $W/NAME.json; fails unless it exits 0
#   ajq NAME ARGS...             queues aj NAME ARGS… (a page's call: apps, tokens, kills, kill or
#                                lift) for ajs
#   ajs                          makes the queued calls in order, in one agents22.py (`many`), each
#                                on a connection of its own as aj's: its JSON in $W/NAME.json
#   newer_than T                 the clock's second is past T (an RFC 3339 time, as created_at)
#   tp TOKEN-ID USER-ID          a connector token's agent id, TOKEN-ID/for:USER-ID
#   job_of NAME                  the job id of $W/NAME.json, a shell_run's result (mj … call)
#   job_pids JOB                 the live pids (not zombies) whose environment holds SALSA_JOB=JOB:
#                                the job's command and its children, on the test sshd
#   job_alive JOB                job_pids JOB finds one
#   until_alive SECONDS JOB...   waits until every JOB has a live process; fails after SECONDS
#   all_gone JOB...              fails unless no JOB has a live process
#   rest_err NAME STATUS CODE RETRYABLE   rest NAME answered HTTP STATUS with exactly the error
#                                envelope {code, message, retryable} for CODE and RETRYABLE
#   retry_after NAME             the Retry-After header of rest or call NAME, "" when there is none
#   kill_rows AGENT              the kills rows of AGENT, oldest first, one JSON array a line:
#                                [seq, action, by, reason, done_at, outcome]
#   adapters_of HANDLE...        how many `salsa adapter` processes run for the handles' sessions
#   target_procs_kill            stops every process the test sshd started (HOME=$SSHD_DIR/home)
#   cleanup22                    the EXIT trap: target_procs_kill, then gate 19's cleanup19
source "$REPO_ROOT/checks/21-per-action-policy-and-confirm/lib.sh"

C22=$REPO_ROOT/checks/22-kill-switch-budgets-and-rate-limits

a22() { python3 -I "$C22/agents22.py" --base "${PUBLIC:?}" --ca "${CA:?}" "$@"; }

aj() { # NAME ARGS...
  local name=$1
  shift
  a22 "$@" >"$W/$name.json" 2>"$W/$name.err" || fail "agents22.py $* ($name) failed: $(tail -c 600 "$W/$name.err")"
}

# A Python start costs more than a call, and a run of the page's calls with nothing between them
# makes them in one: the same requests, in the same order, each answer checked as aj's.
AJQ=()
ajq() { # NAME ARGS...
  local x
  for x in "$@"; do
    [[ $x != *$'\n'* && $x != *$'\x1f'* ]] || fail "ajq $1: an argument holds a newline or 0x1f"
  done
  local IFS=$'\x1f'
  AJQ+=("$*")
}

ajs() {
  ((${#AJQ[@]} > 0)) || fail "ajs: no calls queued"
  local names=("${AJQ[@]%%$'\x1f'*}")
  printf '%s\n' "${AJQ[@]}" | a22 many "$W" 2>"$W/ajs.err" ||
    fail "agents22.py many (${names[*]}) failed: $(tail -c 600 "$W/ajs.err")"
  AJQ=()
}

newer_than() { # T
  local t
  t=$(date -d "$1" +%s) || fail "newer_than: $1 isn't a time"
  (($(date +%s) > t)) # wall clock: T is a time on it
}

tp() { echo "$1/for:$2"; }

job_of() { # NAME
  local j
  j=$(jq -r '.sc.job // empty' "$W/$1.json")
  [[ $j =~ ^j-[0-9a-f]{24}$ ]] || fail "$1: no job id in $(head -c 400 "$W/$1.json")"
  echo "$j"
}

job_pids() { # JOB
  local p state
  for p in $(environ_pids "SALSA_JOB=$1"); do
    state=$(sed -E 's/^.*\) //' "/proc/$p/stat" 2>/dev/null | cut -d' ' -f1)
    [[ -n $state && $state != Z ]] && echo "$p"
  done
  return 0
}

job_alive() { [[ -n $(job_pids "$1") ]]; }

until_alive() { # SECONDS JOB...
  local s=$1 j
  shift
  for j in "$@"; do
    until_ok "$s" job_alive "$j" || fail "job $j has no live process after ${s} s"
  done
}

all_gone() { # JOB...
  local j left=()
  for j in "$@"; do
    if job_alive "$j"; then left+=("$j: $(job_pids "$j" | tr '\n' ' ')"); fi
  done
  ((${#left[@]} == 0)) || fail "jobs still have live processes: ${left[*]}"
}

rest_err() { # NAME STATUS CODE RETRYABLE
  [[ $HTTP_STATUS == "$2" ]] || fail "$1: HTTP $HTTP_STATUS, want $2: $(head -c 400 "$W/$1.body")"
  jq -e --arg c "$3" --argjson r "$4" '(keys == ["error"]) and (.error | keys_unsorted == ["code", "message", "retryable"])
    and .error.code == $c and .error.retryable == $r and (.error.message | type == "string" and length > 0)' \
    "$W/$1.body" >/dev/null 2>&1 || fail "$1: want exactly the error envelope with code $3 and retryable $4, got: $(head -c 400 "$W/$1.body")"
}

retry_after() { # NAME
  grep -i '^retry-after:' "$W/$1.hdr" | head -n 1 | cut -d: -f2- | tr -d ' \r'
}

kill_rows() { # AGENT
  db "SELECT seq, action, by, reason, done_at, outcome FROM kills WHERE principal = ? ORDER BY seq" "$1"
}

adapters_of() { # HANDLE...
  local h sid n=0
  for h in "$@"; do
    sid=$(session_of "$h")
    [[ -n $sid ]] || fail "no 'agent session open' log line for $h"
    if pgrep -f -- "salsa adapter --session $sid( |\$)" >/dev/null; then n=$((n + 1)); fi
  done
  echo "$n"
}

target_procs_kill() {
  [[ -n ${SSHD_DIR:-} ]] || return 0
  local pids
  mapfile -t pids < <(environ_pids "HOME=$SSHD_DIR/home")
  if ((${#pids[@]} > 0)); then
    kill -STOP "${pids[@]}" 2>/dev/null || true
    kill -KILL "${pids[@]}" 2>/dev/null || true
  fi
}

cleanup22() {
  target_procs_kill
  cleanup19
}
