# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 16's helpers, on top of gate 15's (which bring 14, 13, 11, 10, 01 and 00's): `--dev` servers
# on the test sshd with a [recording] table, terminal sessions driven by `salsa-dev probe term
# --script`, the dev recording endpoints, `salsa recording`, and rec.py (recording files, exports,
# floods).
#
#   C16                        this directory
#   rec NAME ARGS...           python3 -I rec.py ARGS…
#   rec_serve NAME [TOML]      the test sshd (once), then salsa serve --dev with TOML (whole tables,
#                              first) and dev-ssh, state in $W/NAME; sets STATE, URL, SWP and
#                              LOG_FILE (gate 14's devserve). Stop it with salsa_stop
#   term_run NAME STEP...      `probe term --script` on $TERM_TARGET (default dev-ssh) at $TERM_SIZE
#                              (default 80x24), one JSON step per argument, out dir $W/NAME, in the
#                              foreground; fails unless it exits 0
#   term_bg NAME STEP...       the same in the background, once session.json is written; sets
#                              BG_PID (the probe) and SID
#   sid_of NAME                the session id of term_run or term_bg NAME
#   events NAME [FILTER]       NAME's events.jsonl, compact, through the jq FILTER
#   saved NAME FILE FILTER     a dev step's saved JSON ($W/NAME/FILE.json) through the jq FILTER
#   recstat SID                GET the dev recording endpoint; the body in $W/recstat.json, the
#                              status in HTTP_STATUS
#   rs FILTER                  the last recstat through the jq FILTER (-e: fails on false or null)
#   spool SID true|false       POST the dev stall; fails unless 200
#   rfile SID                  $STATE/spool/SID.rec
#   rcli NAME ARGS...          `salsa recording ARGS… --state-dir $STATE`; RC, $W/NAME.out, $W/NAME.err
#   want_rcli NAME STATUS      fails unless the last rcli NAME exited STATUS
#   export_jsonl SID OUT       `salsa recording export SID --format jsonl` into OUT; fails unless 0
#   adapter_pid SID            the pid of salsa serve's adapter for SID, or nothing
#   wait_gone SECONDS PID      true once PID is gone (zombies count as gone)
#   seen_value VALUE           remembers VALUE; no_value PATH... fails if a file holds one
#   cleanup16                  the EXIT trap: background probes, then gate 14's cleanup
#   ty COMMAND                 a script step that types COMMAND and Enter
#   waitfor TEXT [MS]          a script step that waits until the screen shows TEXT (default 10 s)
source "$REPO_ROOT/checks/15-keyboard-interactive-and-vault/lib.sh"

C16=$REPO_ROOT/checks/16-terminal-recording-and-playback
BGS=()
BG_PID=""
SID=""
SEEN16=$W/seen16
: >"$SEEN16"

rec() { python3 -I "$C16/rec.py" "$@"; }

rec_serve() { # NAME [TOML]
  local name=$1
  [[ -n ${SSHD_PID:-} ]] || sshd_start
  sshd_allow dev-ssh
  {
    if [[ -n ${2:-} ]]; then printf '%s\n\n' "$2"; fi
    printf '[[target]]\nname = "dev-ssh"\nkind = "ssh"\nhost = "127.0.0.1"\nport = %s\nuser = "%s"\n' \
      "$SSHD_PORT" "$SSHD_USER"
    printf 'host_key_sha256 = "%s"\n' "$SSHD_HOSTKEY"
  } >"$W/$name.toml"
  devserve "$W/$name" "$W/$name.toml"
}

_steps() { # DIR STEP...
  local dir=$1 s
  shift
  mkdir -p "$dir"
  : >"$dir/script.jsonl"
  for s in "$@"; do
    jq -ce . <<<"$s" >>"$dir/script.jsonl" || fail "a script step isn't JSON: $s"
  done
}

term_run() { # NAME STEP...
  local name=$1 rc=0
  shift
  _steps "$W/$name" "$@"
  "$DEV" probe term --url "${SWP:?}" --insecure --target "${TERM_TARGET:-dev-ssh}" --size "${TERM_SIZE:-80x24}" \
    --script "$W/$name/script.jsonl" --out "$W/$name" >"$W/$name/probe.out" 2>"$W/$name/probe.err" </dev/null || rc=$?
  ((rc == 0)) || fail "probe term ($name) exited $rc: $(tail -c 800 "$W/$name/probe.err")"
}

term_bg() { # NAME STEP...
  local name=$1 i
  shift
  _steps "$W/$name" "$@"
  "$DEV" probe term --url "${SWP:?}" --insecure --target "${TERM_TARGET:-dev-ssh}" --size "${TERM_SIZE:-80x24}" \
    --script "$W/$name/script.jsonl" --out "$W/$name" >"$W/$name/probe.out" 2>"$W/$name/probe.err" </dev/null &
  BG_PID=$!
  BGS+=("$BG_PID")
  SID=""
  for ((i = 0; i < 1000; i++)); do # up to 10 s
    SID=$(jq -er .session_id "$W/$name/session.json" 2>/dev/null) && return 0
    SID=""
    alive "$BG_PID" || fail "probe term ($name) exited before it opened: $(tail -c 800 "$W/$name/probe.err")"
    sleep 0.01
  done
  fail "probe term ($name) didn't open within 10 s: $(tail -c 800 "$W/$name/probe.err")"
}

sid_of() { jq -er .session_id "$W/$1/session.json" || fail "probe term ($1) wrote no session id"; }

events() { # NAME [FILTER]
  [[ -f $W/$1/events.jsonl ]] || fail "probe term ($1) wrote no events.jsonl"
  jq -c "${2:-.}" "$W/$1/events.jsonl"
}

saved() { # NAME FILE FILTER
  [[ -f $W/$1/$2.json ]] || fail "probe term ($1) saved no $2.json"
  jq -e "$3" "$W/$1/$2.json"
}

recstat() { # SID
  HTTP_STATUS=$(curl -sS -k -o "$W/recstat.json" -w '%{http_code}' "${URL:?}/api/dev/sessions/$1/recording") ||
    fail "GET the recording endpoint of $1 failed"
}

rs() { jq -e "$1" "$W/recstat.json"; }

spool() { # SID true|false
  local code
  code=$(curl -sS -k -o "$W/spool.json" -w '%{http_code}' -X POST -H 'Content-Type: application/json' \
    -d "{\"stall\":$2}" "${URL:?}/api/dev/sessions/$1/spool") || fail "POST the dev stall of $1 failed"
  [[ $code == 200 ]] || fail "POST /api/dev/sessions/$1/spool {stall:$2} answered $code: $(head -c 300 "$W/spool.json")"
  jq -e --argjson s "$2" '.stalled == $s' "$W/spool.json" >/dev/null ||
    fail "the dev stall of $1 answered $(head -c 300 "$W/spool.json")"
}

rfile() { echo "${STATE:?}/spool/$1.rec"; }

rcli() { # NAME ARGS...
  local name=$1
  shift
  RC=0
  "$SALSA_BIN" recording "$@" --state-dir "${STATE:?}" >"$W/$name.out" 2>"$W/$name.err" </dev/null || RC=$?
}

want_rcli() { # NAME STATUS
  [[ $RC == "$2" ]] ||
    fail "salsa recording ($1) exited $RC, want $2. stdout: $(head -c 400 "$W/$1.out"); stderr: $(head -c 400 "$W/$1.err")"
}

export_jsonl() { # SID OUT
  local rc=0
  "$SALSA_BIN" recording export "$1" --format jsonl --state-dir "${STATE:?}" >"$2" 2>"$2.err" </dev/null || rc=$?
  ((rc == 0)) || fail "salsa recording export $1 --format jsonl exited $rc: $(head -c 400 "$2.err")"
}

adapter_pid() { # SID
  pgrep -P "${SALSA_PID:?}" -f "salsa adapter --session $1" | head -n 1 || true
}

wait_gone() { # SECONDS PID
  local t0
  t0=$(mono_ms)
  while alive "$2"; do
    (($(mono_since "$t0") < $1 * 1000)) || return 1
    sleep 0.05
  done
}

seen_value() { printf '%s\n' "$1" >>"$SEEN16"; }

no_value() { # PATH...
  [[ -s $SEEN16 ]] || fail "no values were collected to look for"
  if grep -rlF -f "$SEEN16" "$@" 2>/dev/null; then
    fail "a value that must not be recorded or logged is in the files above"
  fi
}

cleanup16() {
  local p
  for p in "${BGS[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  for p in "${BGS[@]}"; do wait "$p" 2>/dev/null || true; done
  cleanup14
}

# Script steps, as JSON: type a command and Enter, wait for text, and the rest as literals.
ty() { jq -nc --arg t "$1"$'\r' '{type: $t}'; }
waitfor() { jq -nc --arg w "$1" --argjson ms "${2:-10000}" '{wait: $w, timeout_ms: $ms}'; }
