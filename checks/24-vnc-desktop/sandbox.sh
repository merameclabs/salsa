#!/usr/bin/env bash
# Gate 24: a desktop session's adapter is sandboxed as every adapter is (gates 09 and 23), and
# runs in the full class:
# - /proc: Seccomp 2 with at least 2 filters, NoNewPrivs, no capabilities, not dumpable, no core
#   dumps, a network namespace with only lo;
# - `sandbox applied process=adapter` for its session with landlock=full, seccomp=on and
#   namespaces=user,net; `adapter started` with class=full;
# - the dev probe: reading files (the store, the system's, the testenv's) and writing one are
#   EACCES, signalling the edge EPERM, and a connect kills it: 503, the adapter gone, `adapter killed
#   by seccomp`, and the client's Closed adapter_failed. A new desktop session then works.
set -euo pipefail
source "$REPO_ROOT/checks/24-vnc-desktop/lib.sh"
LISTENER=""
trap 'if [[ -n $LISTENER ]]; then kill "$LISTENER" 2>/dev/null || true; fi; cleanup24' EXIT

vnc_start A
vnc_toml dev-vnc "$A_PORT" >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"
serve_env

hold_desktop D dev-vnc 60000
P=$D_PID
v=$(status_of "$P" Seccomp)
[[ $v == 2 ]] || fail "Seccomp is '$v', want 2 (filter mode)"
v=$(status_of "$P" Seccomp_filters)
if ! [[ $v =~ ^[0-9]+$ ]] || ((v < 2)); then fail "Seccomp_filters is '$v', want at least 2"; fi
v=$(status_of "$P" NoNewPrivs)
[[ $v == 1 ]] || fail "NoNewPrivs is '$v', want 1"
for c in CapPrm CapEff CapBnd CapAmb; do
  v=$(status_of "$P" "$c")
  [[ $v == 0000000000000000 ]] || fail "$c is '$v', want no capabilities"
done
[[ $(stat -c %u "/proc/$P/status") != "$(id -u)" ]] || fail "/proc/$P/status is ours, so the adapter is dumpable"
core=$(awk '/^Max core file size/ { print $5, $6 }' "/proc/$P/limits")
[[ $core == "0 0" ]] || fail "the core file size limit is '$core', want '0 0'"
ifs=$(awk -F: 'NR > 2 { gsub(/ /, "", $1); print $1 }' "/proc/$P/net/dev" | paste -sd, -)
[[ $ifs == lo ]] || fail "its network namespace has the interfaces '$ifs', want only lo"
S=$(regex_quote "$D_SID")
log_has 'sandbox applied' "$S" 'process="?adapter' 'namespaces="?user,net' 'landlock="?full' 'seccomp="?on' ||
  fail "no 'sandbox applied' line for $D_SID with process=adapter, namespaces=user,net, landlock=full and seccomp=on"
log_has 'adapter started' "$S" 'class="?full' || fail "no 'adapter started' line for $D_SID with class=full"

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
probe EACCES op=read "path=$SALSA_STATE/keys/ssh-user-ca"
probe EACCES op=read "path=$A_DIR/x11vnc.log"
probe EACCES op=write "path=$W/sandbox-probe"
[[ ! -e $W/sandbox-probe ]] || fail "the adapter created $W/sandbox-probe"
probe EPERM op=signal "pid=$(tree_role edge)"
alive "$P" || fail "the desktop session's adapter died during the probes"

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
probe_done D 10 || fail "the desktop client didn't end"
jq -e '.closed == "adapter_failed"' "$W/D.json" >/dev/null || fail "the client's outcome: $(cat "$W/D.json"), want adapter_failed"
[[ ! -s $W/accepted ]] || fail "the listener accepted a connection from the adapter: $(cat "$W/accepted")"

desktop after dev-vnc
[[ $RC == 0 ]] || fail "the probe exited $RC: $(tail -c 400 "$W/after.err")"
jq -e '.frames >= 1 and .closed == "client_closed"' "$W/after.json" >/dev/null ||
  fail "a new desktop session after the tripwire: $(cat "$W/after.json") $(tail -c 400 "$W/after.err")"
echo ok
