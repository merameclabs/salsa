# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 47's helpers, on top of gate 46's, which bring 45's (`cleanup45`), 31's (`watch_env`, `call`,
# `pw`, `pw_bg`, `pw_done`, `steps`, `ev`, `evs`, `viewer_of`, `cue`, `sessions`, `fake_since`,
# `lines`), 30's (`fake_start`, `fake_toml`, `dj`, `sid_of`, `gone`), 29's (`audit_entries`), 25's
# (`keep_awake`, `let_sleep`), 24's (`vnc_start`, `desktop`, `probe_done`), 09's (`log_has`,
# `hold_terminal`, `adapter_of`), 05's (`api`, `expect`, `wait_for`, `free_port`, `target_toml`,
# `serve_env`, `cli`, `want_rc`) and 01's (`sshd_start`, `sshd_allow`):
#
#   C47                             this directory
#   port_open PORT [ADDR]           true once ADDR:PORT (default 127.0.0.1) accepts a TCP connection
#   wsproxy_start NAME ARGS...      `salsa-dev testenv wsproxy --json ARGS`;
#                                   sets NAME_PORT, NAME_PIN (its certificate's SHA-256), NAME_LOG
#                                   and NAME_PID
#   websockify_start NAME PORT      websockify on 127.0.0.1, relaying to 127.0.0.1:PORT (as E2B's
#                                   desktops run it); sets NAME_PORT
#   websocat_start NAME PORT        websocat --binary on 127.0.0.1, relaying to 127.0.0.1:PORT (E2B's
#                                   SSH recipe); sets NAME_PORT
#   sandboxes_toml [MAX_TTL_S]      a [sandboxes] table for localhost: domains ["localhost"], cidrs
#                                   127.0.0.1/32 and ::1/128
#   ws_env TOML [SERVE ARGS...]     salsa serve --dev with TOML as its config (an sshd started before
#                                   it is trusted by salsa_start); then serve_env
#   vault NAME VALUE TARGET...      puts VALUE in the vault as NAME, bound to the TARGETs (stdin,
#                                   never an argument)
#   wslog NAME JQ [ARGS...]         jq -e JQ over wsproxy NAME's log, slurped into one array
#   ok NAME                         fails unless MCP call NAME (gate 31's `call`) succeeded
#   failed_with NAME CODE           fails unless MCP call NAME failed with CODE
#   rest NAME METHOD PATH [BODY]    desk.py rest as --dev's agent: $W/NAME.json is {status, json}
#   status_is NAME STATUS           fails unless rest NAME answered STATUS
#   rows FILE                       `salsa target list --json` into FILE
#   row FILE NAME                   target NAME's row from FILE, or null
#   db_dump FILE                    salsa.db's SQL dump into FILE
#   suspended HANDLE [N]            true once the log has N (default 1) `suspending it` lines for
#                                   HANDLE
#   resumed_log HANDLE [N]          true once the log has N (default 1) `agent session resumed`
#                                   lines naming HANDLE
#   opened_sids HANDLE              the session ids of the audit's session.opened entries for
#                                   HANDLE, oldest first, one per line
#   closed_reason SID               the reason of the audit's session.closed entry for SID, or empty
#   removed_reason NAME             the reason of the audit's newest target.removed entry for NAME
#   nowhere VALUE                   fails if VALUE is in salsa serve's stdout or stderr, the audit,
#                                   salsa.db or a wsproxy log (the vault's own file aside)
#   cleanup47                       the EXIT trap: the stand-ins, then gate 46's (45's) cleanup
source "$REPO_ROOT/checks/46-lite-viewer-mcp-apps-embed/lib.sh"

C47="$REPO_ROOT/checks/47-ephemeral-targets-rfb-ssh-over"
WS_PIDS=()
WS_LOGS=()

port_open() { # PORT [ADDR]
  (exec 3<>"/dev/tcp/${2:-127.0.0.1}/$1") 2>/dev/null
}

wsproxy_start() { # NAME ARGS...
  local name=$1 out pid i
  shift
  out=$W/wsproxy-$name.out
  "$DEV" testenv wsproxy --json "$@" >"$out" 2>"$out.err" &
  pid=$!
  WS_PIDS+=("$pid")
  for ((i = 0; i < 1000; i++)); do # up to 10 s
    jq -e .port "$out" >/dev/null 2>&1 && break
    alive "$pid" || fail "salsa-dev testenv wsproxy $* exited early: $(tail -c 400 "$out.err")"
    sleep 0.01
  done
  jq -e '.port and .cert_sha256 and .log_file' "$out" >/dev/null 2>&1 ||
    fail "salsa-dev testenv wsproxy printed no JSON within 10 s: $(head -c 400 "$out")"
  jq -e '.cert_sha256 | test("^[0-9a-f]{64}$")' "$out" >/dev/null || fail "wsproxy $name's cert_sha256: $(cat "$out")"
  printf -v "${name}_PORT" '%s' "$(jq -r .port "$out")"
  printf -v "${name}_PIN" '%s' "$(jq -r .cert_sha256 "$out")"
  printf -v "${name}_LOG" '%s' "$(jq -r .log_file "$out")"
  printf -v "${name}_PID" '%s' "$pid"
  WS_LOGS+=("$(jq -r .log_file "$out")")
}

websockify_start() { # NAME PORT
  local name=$1 port
  port=$(free_port)
  websockify "127.0.0.1:$port" "127.0.0.1:$2" >"$W/websockify-$name.log" 2>&1 &
  WS_PIDS+=("$!")
  wait_for 15 port_open "$port" || fail "websockify ($name) isn't listening on $port: $(tail -c 400 "$W/websockify-$name.log")"
  printf -v "${name}_PORT" '%s' "$port"
}

websocat_start() { # NAME PORT
  local name=$1 port
  port=$(free_port)
  websocat --binary --exit-on-eof "ws-l:127.0.0.1:$port" "tcp:127.0.0.1:$2" >"$W/websocat-$name.log" 2>&1 &
  WS_PIDS+=("$!")
  wait_for 15 port_open "$port" || fail "websocat ($name) isn't listening on $port: $(tail -c 400 "$W/websocat-$name.log")"
  printf -v "${name}_PORT" '%s' "$port"
}

sandboxes_toml() { # [MAX_TTL_S]
  printf '[sandboxes]\ndomains = ["localhost"]\ncidrs = ["127.0.0.1/32", "::1/128"]\n'
  if [[ -n ${1:-} ]]; then printf 'max_ttl_s = %s\n' "$1"; fi
  printf '\n'
}

ws_env() { # TOML [SERVE ARGS...]
  local toml=$1
  shift
  printf '%s\n' "$toml" >"$W/salsa.toml"
  salsa_start --config "$W/salsa.toml" "$@"
  serve_env
}

vault() { # NAME VALUE TARGET...
  local name=$1 value=$2 t args=()
  shift 2
  for t in "$@"; do args+=(--target "$t"); done
  printf '%s' "$value" | "$SALSA_BIN" secret set "$name" "${args[@]}" --replace --state-dir "$SALSA_STATE" \
    >/dev/null 2>"$W/vault-$name.err" || fail "salsa secret set $name: $(cat "$W/vault-$name.err")"
}

wslog() { # NAME JQ [ARGS...]
  local log_var="${1}_LOG"
  shift
  jq -e -s "$@" "${!log_var}" >/dev/null 2>&1
}

ok() { # NAME
  jq -e '.status == 200 and .is_error == false' "$W/$1.json" >/dev/null ||
    fail "call $1 failed: $(head -c 700 "$W/$1.json")"
}

failed_with() { # NAME CODE
  jq -e --arg c "$2" '.is_error == true and .sc.code == $c' "$W/$1.json" >/dev/null ||
    fail "call $1: want error $2, got: $(head -c 700 "$W/$1.json")"
}

rest() { # NAME METHOD PATH [BODY]
  local name=$1
  shift
  dj "$name" rest "$@"
}

status_is() { # NAME STATUS
  jq -e --argjson s "$2" '.status == $s' "$W/$1.json" >/dev/null ||
    fail "rest $1: want HTTP $2, got: $(head -c 700 "$W/$1.json")"
}

rows() { # FILE
  "$SALSA_BIN" target list --json --state-dir "$SALSA_STATE" >"$1" 2>"$1.err" ||
    fail "salsa target list: $(head -c 400 "$1.err")"
}

row() { # FILE NAME
  jq -c --arg n "$2" '[.targets[] | select(.name == $n)] | first // null' "$1"
}

db_dump() { # FILE
  python3 -I -c 'import sqlite3, sys
c = sqlite3.connect("file:" + sys.argv[1] + "?mode=ro", uri=True)
print("\n".join(c.iterdump()))' "$SALSA_STATE/salsa.db" >"$1" 2>"$1.err" || fail "dumping salsa.db: $(head -c 400 "$1.err")"
}

suspended() { # HANDLE [N]
  local n
  n=$(grep -cE "$1.*suspending it" "$SALSA_STATE/stderr" 2>/dev/null || true)
  ((n >= ${2:-1}))
}

resumed_log() { # HANDLE [N]
  local n
  n=$(grep 'agent session resumed' "$SALSA_STATE/stderr" 2>/dev/null | grep -cF "$1" || true)
  ((n >= ${2:-1}))
}

opened_sids() { # HANDLE
  audit_entries "$W/opened-audit.json"
  jq -r --arg h "$1" '.entries[] | select(.action == "session.opened" and .detail.handle == $h) | .subject' \
    "$W/opened-audit.json"
}

closed_reason() { # SID
  audit_entries "$W/closed-audit.json"
  jq -r --arg s "$1" '[.entries[] | select(.action == "session.closed" and .subject == $s) | .detail.reason] | last // empty' \
    "$W/closed-audit.json"
}

removed_reason() { # NAME
  audit_entries "$W/removed-audit.json"
  jq -r --arg n "$1" '[.entries[] | select(.action == "target.removed" and .subject == $n) | .detail.reason] | last // empty' \
    "$W/removed-audit.json"
}

nowhere() { # VALUE
  local f files=("$SALSA_STATE/stderr" "$SALSA_STATE/stdout" "$W/nowhere-audit.json" "$W/nowhere-db.sql")
  audit_entries "$W/nowhere-audit.json"
  db_dump "$W/nowhere-db.sql"
  files+=("${WS_LOGS[@]}")
  for f in "${files[@]}"; do
    [[ -f $f ]] || continue
    if grep -qF -- "$1" "$f"; then fail "a secret value is in $f"; fi
  done
}

cleanup47() {
  local p
  for p in "${WS_PIDS[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  for p in "${WS_PIDS[@]}"; do wait "$p" 2>/dev/null || true; done
  cleanup45
}
