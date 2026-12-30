#!/usr/bin/env bash
# The Salsa client, black-box: a computer whose VNC server Salsa can't dial, reached through
# `salsa-client`, which dials out.
# - `salsa target add box --kind vnc --client` and `salsa target code box`, which prints the code
#   and the enrol command with the server's certificate's pin; the client downloaded from the
#   server's `/download/salsa-client-linux-ARCH` (`[client] downloads`) is the build's own as
#   tools/client/bundle.sh makes it, byte for byte: stripped, with the distributions' ELF
#   interpreter and nothing of /nix/store, with the repository's LICENSE, NOTICE and THIRD-PARTY-NOTICES beside it,
#   and it is the download that runs below.
# - `salsa-client enrol URL CODE --pin SHA256 --vnc 127.0.0.1:PORT` enrols and connects; the code
#   is used up (a second enrolment with it is refused, with the reason, and saves nothing).
# - A person's desktop session (`salsa-dev probe desktop`) on box gets the testenv's picture, and
#   so does an agent's `observe` (an image), both through the client's streams.
# - With the client's VNC server down, an agent's open answers the client's reason, and a
#   person's session fails as target_unreachable. `salsa-client run --vnc HOST:PORT` points it at
#   the VNC server where it is now, and saves that: an observe answers an image, and the enrolment
#   file names the new one.
# - `salsa target remove box`: the open session ends, the client is told it was removed, deletes
#   its enrolment and exits 3, and the server's log says why.
set -euo pipefail
source "$REPO_ROOT/checks/24-vnc-desktop/lib.sh"
CLIENT_BIN=${SALSA_CLIENT_BIN:-$REPO_ROOT/target/release/salsa-client}
CLIENTS=()
cleanup_client() {
  local p
  for p in "${CLIENTS[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  cleanup24
}
trap cleanup_client EXIT
[[ -x $CLIENT_BIN ]] || fail "$CLIENT_BIN is missing (the build.release check builds it)"

arch=$(uname -m)
"$REPO_ROOT/tools/client/bundle.sh" --bin "$CLIENT_BIN" --out "$W/downloads" >/dev/null ||
  fail "tools/client/bundle.sh refused $CLIENT_BIN"
bundle=$W/downloads/salsa-client-linux-$arch
readelf -l "$bundle" | grep -qF "[Requesting program interpreter: /lib/ld-linux-$arch.so.1]" ||
  [[ $arch == x86_64 ]] || fail "the bundle's interpreter: $(readelf -l "$bundle" | grep -i interpreter)"
! readelf -d -l "$bundle" | grep -q /nix/store || fail "the bundle names /nix/store"
! readelf -S "$bundle" | grep -qE '\.debug_(info|line|str)' || fail "the bundle keeps its debug info"
for f in LICENSE NOTICE THIRD-PARTY-NOTICES; do
  cmp -s "$REPO_ROOT/$f" "$W/downloads/$f" || fail "the repository's $f isn't beside the bundle"
done
printf '[client]\ndownloads = "%s"\n' "$W/downloads" >"$W/salsa.toml"

vnc_start D
salsa_start --config "$W/salsa.toml"
pin=$(grep -o 'self-signed certificate sha256=[0-9a-f]*' "$SALSA_STATE/stderr" | head -n 1 | sed 's/.*=//')
[[ ${#pin} == 64 ]] || fail "no certificate pin in the server's log"

"$SALSA_BIN" target add box --kind vnc --client --state-dir "$SALSA_STATE" >/dev/null
"$SALSA_BIN" target code box --state-dir "$SALSA_STATE" >"$W/code.txt"
code=$(head -n 1 "$W/code.txt")
[[ $code =~ ^[0-9A-Z]{4}(-[0-9A-Z]{4}){4}$ ]] || fail "salsa target code printed $(head -c 200 "$W/code.txt")"
# The command it prints is whole: the server's own address, the code and the pin its log names.
grep -qxF "  ./salsa-client enrol $SALSA_URL $code --pin $pin" "$W/code.txt" ||
  fail "salsa target code's command isn't the server's address, the code and its pin: $(head -c 600 "$W/code.txt")"

# The download is the build's own client.
curl -sfk -o "$W/salsa-client" "$SALSA_URL/download/salsa-client-linux-$arch" ||
  fail "the download of salsa-client-linux-$arch failed"
cmp -s "$W/salsa-client" "$bundle" || fail "the download isn't the bundled salsa-client"
chmod +x "$W/salsa-client"
curl -sk -o /dev/null -w '%{http_code}' "$SALSA_URL/download/salsa-client-..%2Fsalsa.db" | grep -qx 404 ||
  fail "a download's name outside the directory wasn't refused"

# Enrol and connect.
"$W/salsa-client" enrol "$SALSA_URL" "$code" --pin "$pin" --vnc "127.0.0.1:$D_PORT" \
  --config "$W/client.json" >"$W/client.out" 2>"$W/client.err" &
CLIENT=$!
CLIENTS+=("$CLIENT")
connected() { grep -q 'connected to' "$W/client.out"; }
wait_for 15 connected || fail "the client didn't connect: $(cat "$W/client.out" "$W/client.err" | tail -c 600)"
[[ $(stat -c %a "$W/client.json") == 600 ]] || fail "the enrolment file isn't 0600"
grep -q '"token": "sct_' "$W/client.json" || fail "the enrolment file holds no token"
# The admin API says so: the computer's host name, and its client connected.
admin() { curl -sfk -H 'Sec-Fetch-Site: same-origin' -H "Origin: $SALSA_URL" "$@"; }
client_connected() {
  admin "$SALSA_URL/api/v1/admin/targets/box" | jq -e --arg h "$(cat /proc/sys/kernel/hostname)" \
    '.client.connected == true and .client.hostname == $h and .client.code_expires_at == null' >/dev/null
}
wait_for 10 client_connected ||
  fail "the admin API's client of box: $(admin "$SALSA_URL/api/v1/admin/targets/box" | jq -c .client)"

# The code was used up: enrolling with it again is refused, and saves nothing.
rc=0
"$W/salsa-client" enrol "$SALSA_URL" "$code" --pin "$pin" --config "$W/again.json" \
  >"$W/again.out" 2>"$W/again.err" || rc=$?
((rc == 1)) || fail "a used code's enrolment exited $rc"
grep -q "isn't valid" "$W/again.err" || fail "a used code's refusal: $(head -c 300 "$W/again.err")"
[[ ! -e $W/again.json ]] || fail "a refused enrolment saved a file"

# A person's session, through the client.
desktop P box --hold-ms 300
((RC == 0)) || fail "the desktop probe on box failed ($RC): $(tail -c 600 "$W/P.err")"
jq -e '.error == null and .surface == [1024, 768] and .frames >= 1' "$W/P.json" >/dev/null ||
  fail "the desktop on box: $(jq -c '{error, surface, frames}' "$W/P.json")"

# An agent's observe, through the client.
"$DEV" mcp call --dev --state-dir "$SALSA_STATE" --open box observe '{}' >"$W/observe.json" 2>"$W/observe.err" ||
  fail "observe on box failed: $(tail -c 400 "$W/observe.err")"
jq -e '.isError != true and any(.content[]; .type == "image")' "$W/observe.json" >/dev/null ||
  fail "observe on box answered no image: $(head -c 400 "$W/observe.json")"
log_has 'a Salsa client.s stream opened target="box"' || fail "the server logged no client stream"

# A session held open, then the target removed: the session ends, the client is told and exits.
hold_desktop H box 60000
"$SALSA_BIN" target remove box --state-dir "$SALSA_STATE" >"$W/remove.out"
# What the CLI says is what follows.
grep -q 'its open sessions end' "$W/remove.out" || fail "salsa target remove said: $(cat "$W/remove.out")"
client_gone() { ! alive "$CLIENT"; }
wait_for 15 client_gone || fail "the client still runs 15 s after its target was removed"
rc=0
wait "$CLIENT" || rc=$?
((rc == 3)) || fail "the removed client exited $rc: $(tail -c 300 "$W/client.err")"
grep -q 'was removed' "$W/client.err" || fail "the removed client said: $(tail -c 300 "$W/client.err")"
[[ ! -e $W/client.json ]] || fail "the removed client kept its enrolment"
probe_done H 15 || fail "the session on box went on after its target was removed"
log_has 'link ended target="box".*why="removed"' || fail "the server didn't log the link's end as removed"

# A client whose VNC server is down: the session fails with the client's reason.
"$SALSA_BIN" target add down --kind vnc --client --state-dir "$SALSA_STATE" >/dev/null
# Its code from the admin API, as the app makes it: the server's URL, pin and downloads with it.
admin -X POST "$SALSA_URL/api/v1/admin/targets/down/client/code" >"$W/down-code.json" ||
  fail "admin_target_client_code on down failed"
jq -e --arg u "$SALSA_URL" --arg p "$pin" --arg f "salsa-client-linux-$arch" \
  '.url == $u and .pin == $p and .downloads == [$f]' "$W/down-code.json" >/dev/null ||
  fail "admin_target_client_code answered $(head -c 400 "$W/down-code.json")"
code=$(jq -r .code "$W/down-code.json")
free=$(python3 -I -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
"$W/salsa-client" enrol "$SALSA_URL" "$code" --pin "$pin" --vnc "127.0.0.1:$free" \
  --config "$W/down.json" >"$W/down.out" 2>"$W/down.err" &
DOWN=$!
CLIENTS+=("$DOWN")
down_connected() { grep -q 'connected to' "$W/down.out"; }
wait_for 15 down_connected || fail "the second client didn't connect: $(tail -c 400 "$W/down.err")"
# An agent's open answers the client's reason; a person's fails as target_unreachable.
rc=0
"$DEV" mcp call --dev --state-dir "$SALSA_STATE" --open down observe '{}' >"$W/F.json" 2>"$W/F.err" || rc=$?
((rc == 1)) || fail "an open on a client with no VNC server exited $rc: $(head -c 400 "$W/F.json")"
grep -q "VNC server at 127.0.0.1:$free isn't reachable" "$W/F.json" "$W/F.err" ||
  fail "the failed open's reason: $(head -c 400 "$W/F.json") $(tail -c 300 "$W/F.err")"
desktop G down
jq -e '.error == "target_unreachable"' "$W/G.json" >/dev/null ||
  fail "a person's session on a client with no VNC server: $(jq -c '{error}' "$W/G.json")"

# The VNC server moved: `run --vnc` saves where it is now, and the target opens through it.
kill -TERM "$DOWN"
wait "$DOWN" || true
"$W/salsa-client" run --vnc "127.0.0.1:$D_PORT" --config "$W/down.json" >"$W/moved.out" 2>"$W/moved.err" &
CLIENTS+=("$!")
moved_connected() { grep -q 'connected to' "$W/moved.out"; }
wait_for 15 moved_connected || fail "the client run with --vnc didn't connect: $(tail -c 400 "$W/moved.err")"
grep -q "VNC server is 127.0.0.1:$D_PORT now (was 127.0.0.1:$free)" "$W/moved.out" ||
  fail "run --vnc said: $(head -c 400 "$W/moved.out")"
jq -e --arg v "127.0.0.1:$D_PORT" '.vnc == $v' "$W/down.json" >/dev/null ||
  fail "run --vnc didn't save the VNC server: $(jq -c 'del(.token)' "$W/down.json")"
"$DEV" mcp call --dev --state-dir "$SALSA_STATE" --open down observe '{}' >"$W/moved.json" 2>"$W/moved.call.err" ||
  fail "observe on down after run --vnc failed: $(tail -c 400 "$W/moved.call.err")"
jq -e '.isError != true and any(.content[]; .type == "image")' "$W/moved.json" >/dev/null ||
  fail "observe on down after run --vnc answered no image: $(head -c 400 "$W/moved.json")"
echo "client: ok"
