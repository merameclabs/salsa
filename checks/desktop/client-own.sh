#!/usr/bin/env bash
# The Salsa client's own RFB server, black-box: the server the Windows client runs over each stream,
# with no VNC server on the computer, here with `--vnc test-pattern`, the client's own picture, on
# any system. Salsa's adapter is the viewer.
# - `--vnc builtin`, the screen of Windows alone, is refused here before the code is used (exit 2,
#   with the reason).
# - `salsa-client enrol URL CODE --pin SHA256 --vnc test-pattern --config client.json` (relative)
#   enrols, saves the enrolment at its absolute path (the one Windows' Run key gets), and connects,
#   offering a test pattern.
# - A person's desktop session (`salsa-dev probe desktop`) gets its 640 × 480 picture.
# - An agent's act (a click, typed text and Ctrl+C) answers a screenshot, and reaches the screen
#   as Windows would be sent it (the client prints it): the button at the point, each character
#   as itself, and Ctrl+C as Control and the C key.
# - `salsa target remove`: the client is told it was removed, and exits 3.
set -euo pipefail
source "$REPO_ROOT/checks/24-vnc-desktop/lib.sh"
CLIENT_BIN=${SALSA_CLIENT_BIN:-$REPO_ROOT/target/release/salsa-client}
CLIENT=""
cleanup_own() {
  [[ -z $CLIENT ]] || kill -TERM "$CLIENT" 2>/dev/null || true
  cleanup24
}
trap cleanup_own EXIT
[[ -x $CLIENT_BIN ]] || fail "$CLIENT_BIN is missing (the build.release check builds it)"

salsa_start
pin=$(grep -o 'self-signed certificate sha256=[0-9a-f]*' "$SALSA_STATE/stderr" | head -n 1 | sed 's/.*=//')
[[ ${#pin} == 64 ]] || fail "no certificate pin in the server's log"
"$SALSA_BIN" target add own --kind vnc --client --state-dir "$SALSA_STATE" >/dev/null
code=$("$SALSA_BIN" target code own --state-dir "$SALSA_STATE" | head -n 1)

# The screen of Windows alone: refused before enrolling, so the code still works below.
rc=0
"$CLIENT_BIN" enrol "$SALSA_URL" "$code" --pin "$pin" --vnc builtin \
  --config "$W/builtin.json" >"$W/builtin.out" 2>"$W/builtin.err" || rc=$?
((rc == 2)) || fail "--vnc builtin off Windows exited $rc: $(tail -c 300 "$W/builtin.err")"
grep -q 'on Windows alone' "$W/builtin.err" || fail "--vnc builtin refused with: $(head -n 2 "$W/builtin.err")"
[[ ! -e $W/builtin.json ]] || fail "--vnc builtin off Windows saved an enrolment"

# A relative --config, kept by its absolute path.
(cd "$W" && exec "$CLIENT_BIN" enrol "$SALSA_URL" "$code" --pin "$pin" --vnc test-pattern \
  --config client.json) >"$W/client.out" 2>"$W/client.err" &
CLIENT=$!
connected() { grep -q 'connected to' "$W/client.out"; }
wait_for 15 connected || fail "the client didn't connect: $(cat "$W/client.out" "$W/client.err" | tail -c 600)"
grep -q 'offering a test pattern' "$W/client.out" || fail "the client offers: $(grep 'connected to' "$W/client.out")"
grep -qF "saved in $W/client.json" "$W/client.out" || fail "the enrolment saved: $(grep 'saved in' "$W/client.out")"
[[ -s $W/client.json ]] || fail "no enrolment in $W/client.json"

# A person's session: the client's own picture.
desktop P own --hold-ms 300
((RC == 0)) || fail "the desktop probe on own failed ($RC): $(tail -c 600 "$W/P.err")"
jq -e '.error == null and .surface == [640, 480] and .frames >= 1' "$W/P.json" >/dev/null ||
  fail "the desktop on own: $(jq -c '{error, surface, frames}' "$W/P.json")"

# An agent's act: a click, text and a shortcut, then a screenshot.
act='{"space": "screen", "return": "screenshot", "actions": [{"type": "click", "x": 100, "y": 50},
  {"type": "type", "text": "Hi!"}, {"type": "key", "keys": "ctrl+c"}]}'
"$DEV" mcp call --dev --state-dir "$SALSA_STATE" --open own act "$act" >"$W/act.json" 2>"$W/act.err" ||
  fail "act on own failed: $(tail -c 400 "$W/act.err")"
jq -e '.isError != true and any(.content[]; .type == "image")' "$W/act.json" >/dev/null ||
  fail "act on own answered no screenshot: $(head -c 400 "$W/act.json")"
# What reached the screen, in order: the button, each character as itself, Ctrl+C as two keys.
want='Left down at 100,50|Left up at 100,50|typed "H"|typed "i"|typed "!"|key 0xa2 down|key 0x43 down|key 0x43 up|key 0xa2 up'
got=$(sed -n 's/^salsa-client: test pattern: //p' "$W/client.out" | grep -v '^key 0xa0 ' | paste -sd '|')
[[ $got == "$want" ]] || fail "the input the screen got: $got (expected $want)"

# Removed: the client is told, and exits 3.
"$SALSA_BIN" target remove own --state-dir "$SALSA_STATE" >/dev/null
client_gone() { ! alive "$CLIENT"; }
wait_for 15 client_gone || fail "the client still runs 15 s after its target was removed"
rc=0
wait "$CLIENT" || rc=$?
CLIENT=""
((rc == 3)) || fail "the removed client exited $rc: $(tail -c 300 "$W/client.err")"
echo "client-own: ok"
