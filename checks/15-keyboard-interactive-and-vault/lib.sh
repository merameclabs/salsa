# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 15's helpers, on top of gate 14's (which bring 13, 11, 10, 01 and 00's): the russh test
# server with passwords and prompts (`salsa-dev testenv authsshd`), the vault through `salsa
# secret`, and `salsa-dev probe term` with answers. Values (passwords, sudo secrets, answers) are
# never a process's argument: they live in files, which printf (a builtin), jq --rawfile and stdin
# redirections read.
#
#   C15                          this directory
#   auth_up NAME CONFIG          `salsa-dev testenv authsshd --json --config CONFIG`; its JSON in
#                                $W/NAME.auth.json. cleanup14 stops it
#   aj NAME FIELD                a field of authsshd NAME's JSON: port, host_key_sha256,
#                                user_ca_keys, principals, auth_log, log_file, pid or dir
#   auth_trust NAME STATE        authsshd NAME trusts the user CA in STATE/keys/ssh-user-ca.pub
#   auth_allow NAME PRINCIPAL... authsshd NAME lists each principal (TARGET/USER)
#   atable TARGET NAME USER [LINE...]   a [[target]] table for authsshd NAME, pinned, then LINEs
#   auth_lines NAME [FILTER]     authsshd NAME's auth.log as compact JSON lines, through the jq
#                                FILTER (default: every line)
#   conns NAME                   how many connections authsshd NAME has accepted
#   new_value FILE [LEN]         LEN (default 24) random letters and digits and a newline in FILE,
#                                mode 0600; remembered for no_values
#   remember FILE                remembers FILE's first line for no_values
#   vset NAME STATE SECRET FILE ARGS...   `salsa secret set SECRET ARGS… --state-dir STATE`, FILE
#                                on stdin; RC, $W/NAME.out, $W/NAME.err
#   answers FILE ROUND...        an --answers file: each ROUND is its answers joined by commas
#                                ("-" is a round with no answers)
#   pt NAME ARGS...              `salsa-dev probe term --url $SWP --insecure --json ARGS…`; RC,
#                                $W/NAME.out, $W/NAME.err
#   want_pt NAME STATUS          fails unless the last `pt NAME` exited STATUS
#   trace NAME [FILTER]          `pt`'s --prompts-out file, $W/NAME.trace, through the jq FILTER
#   n_adapters                   how many adapter processes the server has
#   no_values PATH... [--exclude NAME]   no file under PATH holds a remembered value
#   serve_refuses NAME STATE PATTERN...  `salsa serve --dev --state-dir STATE` exits non-zero
#                                within 15 s without listening, and its stderr matches each PATTERN
source "$REPO_ROOT/checks/14-ssh-certificates-and-host-trust/lib.sh"

C15=$REPO_ROOT/checks/15-keyboard-interactive-and-vault
VALUES=$W/values
: >"$VALUES"

auth_up() { # NAME CONFIG
  local name=$1 out i pid
  out=$W/$name.auth.json
  "$DEV" testenv authsshd --json --config "$2" >"$out" 2>"$out.err" &
  pid=$!
  SSHDS+=("$pid")
  for ((i = 0; i < 1000; i++)); do # up to 10 s
    jq -e .port "$out" >/dev/null 2>&1 && return 0
    if ! alive "$pid"; then
      tail -n 20 "$out.err" >&2
      fail "salsa-dev testenv authsshd ($name) exited early"
    fi
    sleep 0.01
  done
  fail "salsa-dev testenv authsshd ($name) printed no JSON within 10 s"
}

aj() { # NAME FIELD
  jq -r --arg f "$2" '.[$f] // empty' "$W/$1.auth.json"
}

auth_trust() { # NAME STATE
  local file pub
  file=$(aj "$1" user_ca_keys)
  pub=$2/keys/ssh-user-ca.pub
  [[ -n $file ]] || fail "authsshd $1 has no user_ca_keys file"
  [[ -f $pub ]] || fail "$pub is missing: the server should have made its user CA before it listened"
  grep -qxF "$(cat "$pub")" "$file" 2>/dev/null || cat "$pub" >>"$file"
}

auth_allow() { # NAME PRINCIPAL...
  local name=$1 file p
  shift
  file=$(aj "$name" principals)
  [[ -n $file ]] || fail "authsshd $name has no principals file"
  for p in "$@"; do
    grep -qxF "$p" "$file" 2>/dev/null || printf '%s\n' "$p" >>"$file"
  done
}

atable() { # TARGET NAME USER [LINE...]
  local target=$1 name=$2 user=$3
  shift 3
  printf '[[target]]\nname = "%s"\nkind = "ssh"\nhost = "127.0.0.1"\nport = %s\nuser = "%s"\nhost_key_sha256 = "%s"\n' \
    "$target" "$(aj "$name" port)" "$user" "$(aj "$name" host_key_sha256)"
  if (($#)); then printf '%s\n' "$@"; fi
  printf '\n'
}

auth_lines() { # NAME [FILTER]
  local log
  log=$(aj "$1" auth_log)
  [[ -n $log ]] || fail "authsshd $1 has no auth log"
  jq -c "${2:-.}" "$log" 2>/dev/null || fail "authsshd $1's auth log isn't JSON lines: $(tail -n 3 "$log")"
}

conns() { # NAME
  auth_lines "$1" 'select(.event == "connect")' | wc -l
}

new_value() { # FILE [LEN]
  local v=""
  while ((${#v} < ${2:-24})); do
    v+=$(head -c 96 /dev/urandom | base64 -w0 | tr -dc 'A-Za-z0-9')
  done
  v=${v:0:${2:-24}}
  (umask 077 && printf '%s\n' "$v" >"$1")
  printf '%s\n' "$v" >>"$VALUES"
}

remember() { # FILE
  local v
  IFS= read -r v <"$1"
  printf '%s\n' "$v" >>"$VALUES"
}

vset() { # NAME STATE SECRET FILE ARGS...
  local name=$1 state=$2 secret=$3 file=$4
  shift 4
  RC=0
  "$SALSA_BIN" secret set "$secret" "$@" --state-dir "$state" <"$file" >"$W/$name.out" 2>"$W/$name.err" || RC=$?
}

answers() { # FILE ROUND...
  local file=$1 round a sep rsep="" out="[" parts
  shift
  for round in "$@"; do
    out+="${rsep}["
    rsep=","
    if [[ $round != - ]]; then
      sep=""
      IFS=, read -r -a parts <<<"$round"
      for a in "${parts[@]}"; do
        a=${a//\\/\\\\}
        a=${a//\"/\\\"}
        out+="$sep\"$a\""
        sep=","
      done
    fi
    out+="]"
  done
  out+="]"
  printf '%s\n' "$out" >"$file"
  jq -e 'type == "array"' "$file" >/dev/null || fail "answers wrote bad JSON: $(cat "$file")"
}

pt() { # NAME ARGS...
  local name=$1
  shift
  RC=0
  "$DEV" probe term --url "${SWP:?}" --insecure --json "$@" >"$W/$name.out" 2>"$W/$name.err" </dev/null || RC=$?
}

want_pt() { # NAME STATUS
  [[ $RC == "$2" ]] ||
    fail "probe term ($1) exited $RC, want $2. stdout: $(head -c 400 "$W/$1.out"); stderr: $(tail -c 600 "$W/$1.err")"
}

trace() { # NAME [FILTER]
  [[ -f $W/$1.trace ]] || fail "probe term ($1) wrote no --prompts-out file"
  jq -c "${2:-.}" "$W/$1.trace" || fail "probe term ($1)'s --prompts-out isn't JSON lines: $(head -c 400 "$W/$1.trace")"
}

n_adapters() { { pgrep -P "$SALSA_PID" -f 'salsa adapter' || true; } | wc -l; }

no_values() { # PATH... [--exclude NAME]
  local paths=() excl=()
  while (($#)); do
    if [[ $1 == --exclude ]]; then
      excl+=("--exclude=$2")
      shift 2
    else
      paths+=("$1")
      shift
    fi
  done
  [[ -s $VALUES ]] || fail "no values were collected to look for"
  if grep -rlF "${excl[@]}" -f "$VALUES" "${paths[@]}" 2>/dev/null; then
    fail "a password, a sudo secret or an answer is in the files above"
  fi
}

serve_refuses() { # NAME STATE PATTERN...
  local name=$1 state=$2 rc=0 p
  shift 2
  timeout 15 "$SALSA_BIN" serve --dev --listen 127.0.0.1:0 --state-dir "$state" --web-root "$REPO_ROOT/web/dist" \
    >"$W/$name.serve.out" 2>"$W/$name.serve.err" </dev/null || rc=$?
  [[ $rc != 0 && $rc != 124 ]] || fail "$name: salsa serve exited $rc; want it to refuse to start"
  if jq -e 'select(.event? == "listening")' "$W/$name.serve.out" >/dev/null 2>&1; then
    fail "$name: salsa serve listened before it failed"
  fi
  for p in "$@"; do
    grep -q -- "$p" "$W/$name.serve.err" || fail "$name: salsa serve's error doesn't match $p: $(tail -c 400 "$W/$name.serve.err")"
  done
}
