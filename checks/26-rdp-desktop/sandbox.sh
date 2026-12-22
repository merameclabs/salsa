#!/usr/bin/env bash
# Gate 26: an rdp session's adapter is sandboxed as every adapter is (gates 09, 23 and 24), with
# IronRDP, TLS and NTLM inside it, and its display processes as gate 25's:
# - /proc for the adapter, salsa frame and salsa encode: Seccomp 2 with at least 2 filters,
#   NoNewPrivs, no capabilities, not dumpable, no core dumps, a network namespace with only lo;
# - `sandbox applied process=adapter` for its session with landlock=full, seccomp=on and
#   namespaces=user,net, logged before `rdp connected`; `adapter started` with class=full;
# - the dev probe: reading the store and the testenv's files is EACCES, signalling the edge EPERM,
#   and a connect kills the adapter (503, `adapter killed by seccomp`, the client's Closed
#   adapter_failed) with no connection seen. A new rdp session then works.
set -euo pipefail
source "$REPO_ROOT/checks/26-rdp-desktop/lib.sh"
LISTENER=""
trap 'if [[ -n $LISTENER ]]; then kill "$LISTENER" 2>/dev/null || true; fi; cleanup26' EXIT

rdp_start A
rdp_toml dev-rdp "$A_PORT" "$A_CERT" dev-rdp-pw "$A_USER" >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"
serve_env
secret dev-rdp-pw dev-rdp "$A_PASSWORD"

hold_desktop D dev-rdp 60000
display_pids D
P=$D_PID
sandboxed "$P" "the rdp adapter"
sandboxed "$D_FRAME" "the rdp session's salsa frame"
sandboxed "$D_ENCODE" "the rdp session's salsa encode"
S=$(regex_quote "$D_SID")
log_has 'sandbox applied' "$S" 'process="?adapter' 'namespaces="?user,net' 'landlock="?full' 'seccomp="?on' ||
  fail "no 'sandbox applied' line for $D_SID with process=adapter, namespaces=user,net, landlock=full and seccomp=on"
log_has 'adapter started' "$S" 'class="?full' || fail "no 'adapter started' line for $D_SID with class=full"
python3 -I - "$SALSA_STATE/stderr" "$D_SID" <<'PY' || fail "the adapter didn't apply its sandbox before 'rdp connected'"
import sys

lines = [l for l in open(sys.argv[1], errors="replace") if sys.argv[2] in l]
sandboxed = next(i for i, l in enumerate(lines) if "sandbox applied" in l and "adapter" in l)
connected = next(i for i, l in enumerate(lines) if "rdp connected" in l)
sys.exit(0 if sandboxed < connected else 1)
PY

probe() { # WANT KEY=VALUE...: WANT is an errno name
  local want=$1 body
  shift
  body=$(probe_body "$@")
  dev_probe "$D_SID" "$body"
  [[ $HTTP_STATUS == 200 ]] || fail "probe $body: HTTP $HTTP_STATUS, want 200: $(head -c 300 "$RESP")"
  jq -e --arg e "$want" '.ok == false and .errno == $e' "$RESP" >/dev/null || fail "probe $body: $(cat "$RESP"), want $want"
}
probe EACCES op=read path=/etc/passwd
probe EACCES op=read "path=$SALSA_STATE/salsa.db"
probe EACCES op=read "path=$A_LOG"
probe EACCES op=write "path=$W/sandbox-probe"
[[ ! -e $W/sandbox-probe ]] || fail "the adapter created $W/sandbox-probe"
probe EPERM op=signal "pid=$(tree_role edge)"
alive "$P" || fail "the rdp session's adapter died during the probes"

# A connect: seccomp kills the adapter, and no listener sees a connection.
: >"$W/accepted"
python3 -I -c '
import socket, sys
s = socket.socket()
s.bind(("127.0.0.1", 0))
s.listen(16)
print(s.getsockname()[1], flush=True)
while True:
    c, peer = s.accept()
    with open(sys.argv[1], "a") as f:
        f.write(f"{peer}\n")
    c.close()
' "$W/accepted" >"$W/listener.port" &
LISTENER=$!
wait_for 5 test -s "$W/listener.port" || fail "the listener didn't start"
dev_probe "$D_SID" "$(probe_body op=connect "port=$(cat "$W/listener.port")")"
[[ $HTTP_STATUS == 503 ]] || fail "connect: HTTP $HTTP_STATUS ($(head -c 300 "$RESP")); want 503, a dead adapter"
gone_within 2000 "$P" || fail "the adapter $P was still running 2 s after the connect"
wait_for 3 log_has 'adapter killed by seccomp' "$S" || fail "no 'adapter killed by seccomp' line for $D_SID"
probe_done D 10 || fail "the rdp client didn't end"
jq -e '.closed == "adapter_failed"' "$W/D.json" >/dev/null || fail "the client's outcome: $(cat "$W/D.json"), want adapter_failed"
[[ ! -s $W/accepted ]] || fail "the listener accepted a connection from the adapter: $(cat "$W/accepted")"

desktop after dev-rdp
[[ $RC == 0 ]] || fail "the probe exited $RC: $(tail -c 400 "$W/after.err")"
jq -e '.frames >= 1 and .closed == "client_closed"' "$W/after.json" >/dev/null ||
  fail "a new rdp session after the tripwire: $(cat "$W/after.json") $(tail -c 400 "$W/after.err")"
echo ok
