#!/usr/bin/env bash
# Proxmox consoles, black-box, in --dev, against `salsa-dev testenv proxmox`: a stand-in for a
# Proxmox VE node's API (TLS, one API token, a running VM whose console is a vnc testenv, a
# running container whose console is a shell on a PTY, and a stopped VM).
# - Config targets at each guest's vncwebsocket, with the token from the vault as their
#   Authorization and the stand-in's pin: the VM opens as a desktop (typing reaches its xterm) and
#   the container as a terminal (a command, a resize, its exit), each by the API's calls in order:
#   the guest's status, its ticket (vncproxy, termproxy), then the ticket's WebSocket.
# - An agent opens the VM's desktop, and is refused the container's terminal.
# - A stopped VM, a wrong token and a VM the node hasn't each fail with their reason: the word a
#   person's page is told, and Proxmox's own words for an agent. A stopped VM is asked no ticket.
# - A token that may not read a guest's status (a second stand-in, --no-audit) still opens a
#   running VM's console; a stopped VM's, which Proxmox gives a ticket and then only ends, fails
#   with the reason Salsa can give.
# - A VM with no serial port says so in its terminal, as Proxmox does, and ends.
# - Test connection passes for the terminal, and names a stopped VM.
# - The token and the tickets are in no log, no audit entry and not in salsa.db.
# - The CLI refuses an SSH account's flags for a console's terminal, a container's console as a
#   vnc target and a password secret for a console, and lists a terminal with no user or host key.
set -euo pipefail
source "$REPO_ROOT/checks/47-ephemeral-targets-rfb-ssh-over/lib.sh"
trap cleanup47 EXIT

hex() { od -An -N"$1" -tx1 /dev/urandom | tr -d ' \n'; }
TOKEN="PVEAPIToken=root@pam!salsa=$(hex 4)-$(hex 2)-$(hex 2)-$(hex 2)-$(hex 6)"
WRONG="PVEAPIToken=root@pam!salsa=$(hex 16)"
PW=$(head -c 30 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 8)
[[ ${#PW} == 8 ]] || fail "couldn't make a password"
(
  umask 077
  printf '%s\n' "$PW" >"$W/vnc-password"
  printf '%s\n' "$TOKEN" >"$W/pve-token"
)

vnc_start V --password-file "$W/vnc-password"
"$DEV" testenv proxmox --json --token-file "$W/pve-token" --vnc "127.0.0.1:$V_PORT" \
  --vnc-password-file "$W/vnc-password" >"$W/proxmox.out" 2>"$W/proxmox.err" &
WS_PIDS+=("$!")
wait_for 10 jq -e .port "$W/proxmox.out" >/dev/null || fail "salsa-dev testenv proxmox printed no JSON: $(tail -c 400 "$W/proxmox.err")"
jq -e '.node == "pve" and .vm == 100 and .container == 101 and .stopped == 102
    and (.cert_sha256 | test("^[0-9a-f]{64}$"))' "$W/proxmox.out" >/dev/null || fail "the stand-in's JSON: $(cat "$W/proxmox.out")"
# A second node, whose token may not read a guest's status.
"$DEV" testenv proxmox --json --no-audit --token-file "$W/pve-token" --vnc "127.0.0.1:$V_PORT" \
  --vnc-password-file "$W/vnc-password" >"$W/blind.out" 2>"$W/blind.err" &
WS_PIDS+=("$!")
wait_for 10 jq -e .port "$W/blind.out" >/dev/null || fail "the --no-audit stand-in printed no JSON: $(tail -c 400 "$W/blind.err")"
B_LOG=$(jq -r .log_file "$W/blind.out")
WS_LOGS+=("$B_LOG")
P_PORT=$(jq -r .port "$W/proxmox.out")
P_PIN=$(jq -r .cert_sha256 "$W/proxmox.out")
P_LOG=$(jq -r .log_file "$W/proxmox.out")
WS_LOGS+=("$P_LOG")
BASE="wss://localhost:$P_PORT/api2/json/nodes"

console() { # NAME KIND NODE/GUEST/VMID REF [STAND-IN'S JSON]
  local out=${5:-$W/proxmox.out}
  printf '[[target]]\nname = "%s"\nkind = "%s"\nurl = "wss://localhost:%s/api2/json/nodes/%s/vncwebsocket"\n' \
    "$1" "$2" "$(jq -r .port "$out")" "$3"
  printf 'cert_sha256 = "%s"\nheaders = { Authorization = "%s" }\n\n' "$(jq -r .cert_sha256 "$out")" "$4"
}
toml=$(
  console pve-vm vnc pve/qemu/100 pve-token
  console pve-ct ssh pve/lxc/101 pve-token
  console pve-stopped vnc pve/qemu/102 pve-token
  console pve-wrong vnc pve/qemu/100 wrong-token
  console pve-missing vnc pve/qemu/999 pve-token
  console pve-serial ssh pve/qemu/100 pve-token
  console blind-vm vnc pve/qemu/100 pve-token "$W/blind.out"
  console blind-stopped vnc pve/qemu/102 pve-token "$W/blind.out"
)
ws_env "$toml"
vault pve-token "$TOKEN" pve-vm pve-ct pve-stopped pve-missing pve-serial blind-vm blind-stopped
vault wrong-token "$WRONG" pve-wrong

plog() { # JQ [ARGS...]: over the stand-in's log, slurped into one array
  jq -e -s "$@" "$P_LOG" >/dev/null 2>&1
}
calls() { # GUEST/VMID: the stand-in's requests for it, as "METHOD LAST STATUS" lines
  jq -r --arg g "/nodes/pve/$1/" 'select(.method != null and (.path | contains($g))) | "\(.method) \(.path | split("/") | last) \(.status)"' "$P_LOG"
}
terminal() { # NAME TARGET STEP...
  local name=$1 target=$2
  shift 2
  mkdir -p "$W/term-$name"
  printf '%s\n' "$@" >"$W/term-$name/script.jsonl"
  RC=0
  "$DEV" probe term --url "$SALSA_SWP" --insecure --target "$target" --script "$W/term-$name/script.jsonl" \
    --out "$W/term-$name" >"$W/term-$name/probe.out" 2>"$W/term-$name/probe.err" </dev/null || RC=$?
}

# --- 1. A VM's console is a desktop -------------------------------------------------------------
desktop D1 pve-vm --type "echo pve-typed >$W/typed-vm" --hold-ms 500
[[ $RC == 0 ]] || fail "a person's desktop on pve-vm: $RC: $(tail -c 600 "$W/D1.err")"
wait_for 10 test -s "$W/typed-vm" || fail "the typing on pve-vm never reached the VM's xterm"
[[ $(calls qemu/100 | head -3 | tr '\n' ',') == "GET current 200,POST vncproxy 200,GET vncwebsocket 101," ]] ||
  fail "the VM's console wasn't asked for as status, vncproxy, vncwebsocket: $(calls qemu/100 | tr '\n' ',')"
plog 'all(.[] | select(.method != null); .headers | index("authorization") != null)' ||
  fail "a request without the Authorization header: $(tail -c 600 "$P_LOG")"
log_has 'proxmox ticket' 'vmid=100' || fail "no 'proxmox ticket' line for VM 100"
echo "ok: a VM's console opens as a desktop: its status, a vncproxy ticket, the ticket's WebSocket, and typing reaches it"

# --- 2. A container's console is a terminal ------------------------------------------------------
terminal T1 pve-ct '{"wait": "salsa-ct:~#"}' '{"type": "stty size; echo ct-$((6*7))\r"}' '{"wait": "ct-42"}' \
  '{"resize": [100, 30]}' '{"type": "stty size\r"}' '{"wait": "30 100"}' '{"scrollback": "screen"}' \
  '{"type": "exit\r"}' '{"wait_closed": true}'
[[ $RC == 0 ]] || fail "a person's terminal on pve-ct: $RC: $(tail -c 800 "$W/term-T1/probe.err")"
jq -e '.lines | any(. == "24 80")' "$W/term-T1/screen.json" >/dev/null ||
  fail "the terminal's first size wasn't the session's 80x24: $(jq -c .lines "$W/term-T1/screen.json")"
[[ $(calls lxc/101 | head -3 | tr '\n' ',') == "GET current 200,POST termproxy 200,GET vncwebsocket 101," ]] ||
  fail "the container's console wasn't asked for as status, termproxy, vncwebsocket: $(calls lxc/101 | tr '\n' ',')"
echo "ok: a container's console opens as a terminal: a termproxy ticket, a command, a resize, and its exit ends the session"

# --- 3. An agent ------------------------------------------------------------------------------------
call o1 session_open '{"target": "pve-vm", "open_key": "pve-1"}'
ok o1
jq -e '(.images | length) == 1' "$W/o1.json" >/dev/null || fail "an agent's open of the VM's desktop returned no image"
call o2 session_open '{"target": "pve-ct", "open_key": "pve-2"}'
failed_with o2 invalid_request
jq -e '.sc.message | contains("Proxmox console") and contains("SSH")' "$W/o2.json" >/dev/null ||
  fail "an agent's open of the container's terminal: $(jq -c .sc "$W/o2.json")"
echo "ok: an agent opens the VM's desktop, and is refused the container's terminal with the reason"

# --- 4. Failures, with their reason ---------------------------------------------------------------
refused() { # NAME TARGET CODE WORD: a person's open fails with CODE, and its Error says WORD
  desktop "$1" "$2" --expect-error "$3"
  [[ $RC == 0 ]] || fail "a person's open of $2 should fail $3: $RC: $(tail -c 600 "$W/$1.err")"
  jq -e --arg w "$4" '.error_message == $w' "$W/$1.json" >/dev/null ||
    fail "$2's Error should say $4: $(jq -c '{error_message}' "$W/$1.json")"
}
refused D2 pve-stopped target_unreachable proxmox_not_running
[[ $(calls qemu/102 | tr '\n' ',') == "GET current 200," ]] || fail "a stopped VM was asked more than its status: $(calls qemu/102 | tr '\n' ',')"
call f1 session_open '{"target": "pve-stopped", "open_key": "pve-f1"}'
failed_with f1 target_unavailable
jq -e '.sc.message | contains("VM 102 on node pve is stopped")' "$W/f1.json" >/dev/null ||
  fail "an agent's open of a stopped VM: $(jq -c .sc "$W/f1.json")"
refused D3 pve-wrong auth_failed proxmox_token
plog 'any(.[]; .status == 401)' || fail "the wrong token wasn't the stand-in's 401: $(tail -c 600 "$P_LOG")"
call f2 session_open '{"target": "pve-wrong", "open_key": "pve-f2"}'
failed_with f2 auth_failed
jq -e '.sc.message | contains("HTTP 401 Authentication failed!")' "$W/f2.json" >/dev/null ||
  fail "an agent's open with a wrong token: $(jq -c .sc "$W/f2.json")"
refused D4 pve-missing target_unreachable proxmox_refused
call f3 session_open '{"target": "pve-missing", "open_key": "pve-f3"}'
failed_with f3 target_unavailable
jq -e '.sc.message | contains("qemu-server/999.conf'"'"' does not exist")' "$W/f3.json" >/dev/null ||
  fail "an agent's open of a VM the node hasn't: $(jq -c .sc "$W/f3.json")"
echo "ok: a stopped VM, a wrong token and a missing VM each fail with their reason, for a person and an agent"

# A token that may not read a guest's status: a running VM opens all the same, and a stopped one's
# console, which Proxmox gives a ticket and then only ends, says what Salsa can.
desktop D5 blind-vm --hold-ms 200
[[ $RC == 0 ]] || fail "a VM's console with a token that reads no status: $RC: $(tail -c 600 "$W/D5.err")"
refused D6 blind-stopped target_unreachable proxmox_refused
[[ $(jq -r 'select(.method != null and (.path | contains("/qemu/102/"))) | "\(.method) \(.path | split("/") | last) \(.status)"' "$B_LOG" | tr '\n' ',') \
  == "GET current 403,POST vncproxy 200,GET vncwebsocket 101," ]] || fail "the blind stopped VM's calls: $(tail -c 600 "$B_LOG")"
call f4 session_open '{"target": "blind-stopped", "open_key": "pve-f4"}'
failed_with f4 target_unavailable
jq -e '.sc.message | contains("ended VM 102'"'"'s console before it showed anything")' "$W/f4.json" >/dev/null ||
  fail "an agent's open of a stopped VM whose status can't be read: $(jq -c .sc "$W/f4.json")"
echo "ok: a token that reads no status opens a running VM, and a stopped VM's console that only ends says so"

# --- 5. A VM with no serial port ------------------------------------------------------------------
terminal T2 pve-serial '{"wait": "unable to find a serial interface"}' '{"wait_closed": true}'
[[ $RC == 0 ]] || fail "a VM's terminal with no serial port: $RC: $(tail -c 800 "$W/term-T2/probe.err")"
echo "ok: a VM with no serial port says so in its terminal, and the session ends"

# --- 6. Test connection ---------------------------------------------------------------------------
rest t1 POST /admin/targets/pve-ct/test
jq -e '.status == 200 and .json.ok == true and .json.sign_in == "passed"' "$W/t1.json" >/dev/null ||
  fail "Test connection on the container's terminal: $(head -c 600 "$W/t1.json")"
rest t2 POST /admin/targets/pve-stopped/test
jq -e '.json.ok == false and .json.code == "target_unreachable" and .json.why == "proxmox_not_running" and .json.reach == "passed"' "$W/t2.json" >/dev/null ||
  fail "Test connection on a stopped VM: $(head -c 600 "$W/t2.json")"
echo "ok: Test connection passes for the terminal, and names a stopped VM"

# --- 7. The secrets stay secret -------------------------------------------------------------------
nowhere "${TOKEN#PVEAPIToken=}"
nowhere "${WRONG#PVEAPIToken=}"
nowhere "$PW"
nowhere "PVEVNC:"
nowhere "vncticket"
echo "ok: the token, the tickets and the VNC password are in no log, no audit entry and not in salsa.db"

# --- 8. The CLI -------------------------------------------------------------------------------------
cli c1 target add bad-a --kind ssh --url "$BASE/pve/lxc/101/vncwebsocket" --user root --host-key "SHA256:$(printf 'A%.0s' {1..43})"
[[ $RC != 0 ]] && grep -q 'no SSH in it' "$W/c1.err" || fail "an SSH user for a console's terminal: $RC: $(cat "$W/c1.err")"
cli c2 target add bad-b --kind vnc --url "$BASE/pve/lxc/101/vncwebsocket"
[[ $RC != 0 ]] && grep -q 'opens as a terminal' "$W/c2.err" || fail "a container's console as a vnc target: $RC: $(cat "$W/c2.err")"
cli c3 target add bad-c --kind vnc --url "$BASE/pve/qemu/100/vncwebsocket" --password-ref some-pw
[[ $RC != 0 ]] && grep -q 'ticket' "$W/c3.err" || fail "a password secret for a console: $RC: $(cat "$W/c3.err")"
# A URL that is nearly a console's is named before any SSH flag is asked for.
for near in "$BASE/pve/lxc/101/vncwebsocket/" "$BASE/pve/lxc/abc/vncwebsocket" "$BASE/pve/lxc/101/vncwebsocket?port=1"; do
  cli c5 target add bad-d --kind ssh --url "$near" --header Authorization=pve-token --cert-sha256 "$P_PIN"
  [[ $RC != 0 ]] && grep -q "isn't a guest's console" "$W/c5.err" && ! grep -q -- '--user\|--host-key' "$W/c5.err" ||
    fail "a near-console URL for a console's terminal: $near: $RC: $(cat "$W/c5.err")"
done
cli c4 target add good-ct --kind ssh --url "$BASE/pve/lxc/101/vncwebsocket" --header Authorization=pve-token --cert-sha256 "$P_PIN"
want_rc c4 0
rows "$W/list.json"
row "$W/list.json" good-ct | jq -e --arg u "$BASE/pve/lxc/101/vncwebsocket" '.kind == "ssh" and .url == $u and .user == null
    and .principal == null and .host_key_sha256 == null and .headers == [{name: "Authorization", secret: "pve-token"}]' >/dev/null ||
  fail "good-ct's row: $(row "$W/list.json" good-ct)"
echo "ok: the CLI refuses an SSH user, a near-console URL, a container as a vnc target and a password secret, and lists a console's terminal"
