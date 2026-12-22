#!/usr/bin/env bash
# Gate 47: WebSocket targets, black-box, in --dev.
# - Two stand-ins for an E2B sandbox: `testenv wsproxy` (TLS, wanting e2b-traffic-access-token) in
#   front of websockify (to a vnc testenv) and of websocat --binary (to the test sshd).
# - Config targets over them, with the header's value from the vault and each proxy's pin: a
#   person's desktop and terminal, an agent's ssh job and desktop image; the proxy's log (101, the
#   header's name, the binary subprotocol, no Origin or cookie).
# - Failures: a header naming an unbound secret, a wrong value (the proxy's 403), a wrong pin.
# - The token is in no log, no audit entry and not in salsa.db.
# - The CLI refuses ws://, an rdp --url, --url with --host, a Host header and an sbx- name, and lists a
#   WebSocket target's url and headers.
set -euo pipefail
source "$REPO_ROOT/checks/47-ephemeral-targets-rfb-ssh-over/lib.sh"
trap cleanup47 EXIT

TOKEN=tok-$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')
WRONG=tok-wrong-$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')
ZEROS=$(printf '0%.0s' {1..64})
HEADER=e2b-traffic-access-token

sshd_start
vnc_start V
websockify_start WV "$V_PORT"
websocat_start WS "$SSHD_PORT"
wsproxy_start PV --to "127.0.0.1:$WV_PORT" --require-header "$HEADER=$TOKEN"
wsproxy_start PS --to "127.0.0.1:$WS_PORT" --require-header "$HEADER=$TOKEN"
sshd_allow ssh-ws

vnc_ws() { # NAME REF PIN
  printf '[[target]]\nname = "%s"\nkind = "vnc"\nurl = "wss://localhost:%s/websockify"\ncert_sha256 = "%s"\n' "$1" "$PV_PORT" "$3"
  printf 'headers = { "%s" = "%s" }\n\n' "$HEADER" "$2"
}
toml=$(
  vnc_ws vnc-ws ws-token "$PV_PIN"
  vnc_ws vnc-ws-unbound never-set "$PV_PIN"
  vnc_ws vnc-ws-wrong wrong-token "$PV_PIN"
  vnc_ws vnc-ws-badpin ws-token "$ZEROS"
  printf '[[target]]\nname = "ssh-ws"\nkind = "ssh"\nurl = "wss://127.0.0.1:%s/"\nuser = "%s"\nhost_key_sha256 = "%s"\n' \
    "$PS_PORT" "$SSHD_USER" "$SSHD_HOSTKEY"
  printf 'cert_sha256 = "%s"\nheaders = { "%s" = "ws-token" }\n\n' "$PS_PIN" "$HEADER"
)
ws_env "$toml"
vault ws-token "$TOKEN" vnc-ws vnc-ws-badpin ssh-ws
vault wrong-token "$WRONG" vnc-ws-wrong

# --- 1. A person's desktop and terminal ----------------------------------------------------------
desktop D1 vnc-ws --type "echo ws47-typed >$W/typed-vnc" --hold-ms 500
[[ $RC == 0 ]] || fail "a person's desktop on vnc-ws: $RC: $(tail -c 600 "$W/D1.err")"
wait_for 10 test -s "$W/typed-vnc" || fail "the typing on vnc-ws never reached the desktop's xterm"
HOLD_TARGET=ssh-ws hold_terminal T1 1000
probe_done T1 20 || fail "the person's terminal on ssh-ws didn't end"
wslog PV 'any(.[]; .status == 101)' || fail "wsproxy PV logged no 101: $(tail -c 600 "$PV_LOG")"
wslog PS 'any(.[]; .status == 101)' || fail "wsproxy PS logged no 101: $(tail -c 600 "$PS_LOG")"
echo "ok: a person's desktop (typing reached the xterm) and terminal over WebSocket"

# --- 2. An agent's ssh session and desktop ---------------------------------------------------------
call o1 session_open '{"target": "ssh-ws", "open_key": "ws-1"}'
ok o1
H1=$(jq -er .sc.handle "$W/o1.json")
call j1 shell_run "$(jq -cn --arg h "$H1" '{handle: $h, cmd: "printf ws-ok", login: false}')"
ok j1
jq -e '.sc.head == "ws-ok"' "$W/j1.json" >/dev/null || fail "shell_run over WebSocket: $(head -c 600 "$W/j1.json")"
call o2 session_open '{"target": "vnc-ws", "open_key": "ws-2"}'
ok o2
jq -e '(.images | length) == 1' "$W/o2.json" >/dev/null || fail "the desktop's open over WebSocket returned no image"
echo "ok: an agent's shell_run and desktop image over WebSocket"

# --- 3. What the front saw ------------------------------------------------------------------------
for p in PV PS; do
  wslog "$p" --arg h "$HEADER" 'any(.[]; .status == 101 and (.headers | index($h)) != null and .protocol == "binary"
      and (.headers | index("origin")) == null and (.headers | index("cookie")) == null)' ||
    fail "wsproxy $p: no upgrade with the header, protocol binary and no Origin or cookie: $(tail -c 800 "$(eval echo "\$${p}_LOG")")"
done
echo "ok: each upgrade carried the header and the binary subprotocol, and no Origin or cookie"

# --- 4. Failures ------------------------------------------------------------------------------------
call f1 session_open '{"target": "vnc-ws-unbound", "open_key": "ws-f1"}'
failed_with f1 auth_failed
jq -e --arg h "$HEADER" '.sc.message | contains("header " + $h) and contains("never-set")' "$W/f1.json" >/dev/null ||
  fail "an unbound header secret's message: $(jq -c .sc "$W/f1.json")"
wait_for 5 log_has 'target header secret unavailable' 'never-set' || fail "no 'target header secret unavailable' line"
call f2 session_open '{"target": "vnc-ws-wrong", "open_key": "ws-f2"}'
failed_with f2 auth_failed
wslog PV 'any(.[]; .status == 403)' || fail "the wrong token wasn't the front's 403: $(tail -c 600 "$PV_LOG")"
call f3 session_open '{"target": "vnc-ws-badpin", "open_key": "ws-f3"}'
failed_with f3 host_key_mismatch
# The adapter's words about the WebSocket server's certificate, never the rdp pin's.
jq -e '.sc.message | contains("wss://") and contains("pin") and (contains("rdp") | not)' "$W/f3.json" >/dev/null ||
  fail "a vnc WebSocket target's wrong pin should say what the adapter says: $(jq -c .sc "$W/f3.json")"
desktop D2 vnc-ws-badpin --expect-error certificate_mismatch
[[ $RC == 0 ]] || fail "a person's desktop with a wrong pin: $RC: $(tail -c 600 "$W/D2.err")"
echo "ok: an unbound secret and a wrong value are auth_failed; a wrong pin host_key_mismatch (certificate_mismatch for a person)"

# --- 5. The token stays secret ------------------------------------------------------------------------
nowhere "$TOKEN"
nowhere "$WRONG"
echo "ok: the header's values are in no log, no audit entry and not in salsa.db"

# --- 6. The CLI -------------------------------------------------------------------------------------
cli c1 target add bad-a --kind vnc --url "ws://localhost:1/"
[[ $RC != 0 ]] && grep -q 'wss://' "$W/c1.err" || fail "--url ws://: $RC: $(cat "$W/c1.err")"
cli c2 target add bad-b --kind rdp --url "wss://localhost:1/" --cert-sha256 "$ZEROS" --user u --password-ref p --auth ntlm
[[ $RC != 0 ]] && grep -qi 'websocket' "$W/c2.err" || fail "an rdp --url: $RC: $(cat "$W/c2.err")"
cli c3 target add bad-c --kind vnc --url "wss://localhost:1/" --host 127.0.0.1 --port 1
[[ $RC != 0 ]] || fail "--url with --host and --port was accepted"
cli c4 target add bad-d --kind vnc --url "wss://localhost:1/" --header "Host=ws-token"
[[ $RC != 0 ]] || fail "a Host header was accepted"
cli c5 target add sbx-mine --kind vnc --host 127.0.0.1 --port 1
[[ $RC != 0 ]] && grep -q 'sbx-' "$W/c5.err" || fail "an sbx- name: $RC: $(cat "$W/c5.err")"
cli c6 target add good-ws --kind vnc --url "wss://localhost:1/x?y=1" --header "$HEADER=ws-token" --cert-sha256 "$ZEROS"
want_rc c6 0
rows "$W/list.json"
row "$W/list.json" good-ws | jq -e --arg h "$HEADER" --arg z "$ZEROS" '.url == "wss://localhost:1/x?y=1"
    and .headers == [{name: $h, secret: "ws-token"}] and .owner == null and .expires_at == null and .source == "cli"
    and .cert_sha256 == $z' >/dev/null || fail "good-ws's row: $(row "$W/list.json" good-ws)"
row "$W/list.json" ssh-ws | jq -e '.url != null and .owner == null' >/dev/null || fail "ssh-ws's row: $(row "$W/list.json" ssh-ws)"
"$SALSA_BIN" target list --state-dir "$SALSA_STATE" >"$W/table.out"
grep -E '^good-ws +wss://localhost:1/x ' "$W/table.out" >/dev/null || fail "the table's ADDRESS for good-ws: $(grep good-ws "$W/table.out")"
echo "ok: the CLI refuses ws://, an rdp --url, --url with --host, a Host header and an sbx- name, and lists good-ws"
