#!/usr/bin/env bash
# salsa serve on a port held from its pick (gate 00's held_port, tools/held_port.py), which it
# takes over as a service manager passes it its sockets (LISTEN_FDS: salsa_supervisor::activation).
# A check names the server's port before the server starts (its public URL, an IdP's redirect URI),
# so it picks the port first; picked and let go, another bind could take it before the server's.
# - Taken on purpose between the pick and the start: a port free_port picked is taken; a held one
#   can't be, by TCP (with SO_REUSEADDR or without) or UDP, and a connection to it is refused, as
#   to a free port.
# - salsa serve then starts on it, on the sockets passed (its log says so), with WebTransport on
#   the UDP socket held beside it, and answers there.
# - Started again on the same port, it binds the port itself (nothing holds it any more).
# - Sockets passed for another address than --listen's are refused at the start, with both named.
# - A port held by a script that exits is let go.
# - No check script takes login_start's PORT from free_port, and no browser spec gives salsa serve
#   (or the cluster's front) a port that isn't a heldPort().
set -euo pipefail
source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"
W=$(mktemp -d "${GATE_TMP:-/tmp}/held-port.XXXXXX")
cleanup() { salsa_stop || true; }
trap cleanup EXIT

# take KIND PORT [reuse]: binds 127.0.0.1:PORT (TCP that listens, or UDP) and lets it go; exits 0
# when it could, 1 when the port was in use.
take() {
  python3 -I - "$@" <<'PY'
import errno, socket, sys
kind, port = sys.argv[1], int(sys.argv[2])
s = socket.socket(socket.AF_INET, socket.SOCK_STREAM if kind == "tcp" else socket.SOCK_DGRAM)
if sys.argv[3:] == ["reuse"]:
    s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
try:
    s.bind(("127.0.0.1", port))
    if kind == "tcp":
        s.listen()
except OSError as e:
    if e.errno != errno.EADDRINUSE:
        raise
    sys.exit(1)
PY
}

# 1. The gap held_port closes: a port free_port picked is taken by the next bind.
picked=$(free_port)
take tcp "$picked" || fail "a port free_port picked ($picked) couldn't be taken: the check would show nothing"

# 2. A held port can't be taken between the pick and the start.
PORT=$(held_port)
[[ $PORT =~ ^[0-9]+$ ]] || fail "held_port printed '$PORT'"
for how in "tcp $PORT" "tcp $PORT reuse" "udp $PORT" "udp $PORT reuse"; do
  # shellcheck disable=SC2086  # the words are take's arguments
  if take $how; then fail "the held port was taken on purpose: take $how bound it"; fi
done
if curl -sS -k --max-time 5 -o /dev/null "https://127.0.0.1:$PORT/healthz" 2>"$W/curl.err"; then
  fail "a connection to the held port, before salsa serve, was answered"
fi
grep -q 'Could not connect\|Connection refused\|Failed to connect' "$W/curl.err" ||
  fail "a connection to the held port wasn't refused: $(cat "$W/curl.err")"

# 3. salsa serve starts on it, on the sockets held.
SALSA_LISTEN=127.0.0.1:$PORT salsa_start --webtransport on
[[ $SALSA_URL == "https://127.0.0.1:$PORT" ]] || fail "salsa serve listens at $SALSA_URL, not on the held port $PORT"
grep -q 'serving on the sockets passed in LISTEN_FDS.*udp=true' "$SALSA_STATE/stderr" ||
  fail "salsa serve didn't say it serves on the sockets passed, with UDP: $(tail -n 20 "$SALSA_STATE/stderr")"
startup=$(jq -cR 'fromjson? | select(.event? == "listening")' "$SALSA_STATE/stdout" | head -n 1)
[[ $(jq -r .webtransport <<<"$startup") == "https://127.0.0.1:$PORT/swp" ]] ||
  fail "WebTransport isn't on the held UDP socket: $startup"
[[ $(curl -sS -k --max-time 10 "https://127.0.0.1:$PORT/healthz") == ok ]] || fail "/healthz didn't answer ok on the held port"
if take tcp "$PORT"; then fail "the port was taken while salsa serve listened on it"; fi
salsa_stop || fail "salsa serve on the held port didn't stop cleanly"

# 4. Again on the same port: nothing holds it now, and salsa serve binds it itself.
SALSA_KEEP_STATE=1 SALSA_LISTEN=127.0.0.1:$PORT salsa_start --webtransport on
[[ $SALSA_URL == "https://127.0.0.1:$PORT" ]] || fail "the restart listens at $SALSA_URL, not on $PORT"
if grep -q 'serving on the sockets passed' "$SALSA_STATE/stderr"; then
  fail "the restart said it serves on sockets passed: nothing held the port"
fi
salsa_stop || fail "the restarted salsa serve didn't stop cleanly"

# 5. Sockets passed for another address than --listen's: refused at the start, both named.
other=$(held_port)
rc=0
timeout 20 python3 -I "$REPO_ROOT/tools/held_port.py" exec --port "$other" -- \
  "$SALSA_BIN" serve --dev --listen "127.0.0.2:$other" --state-dir "$W/other" >"$W/other.out" 2>"$W/other.err" </dev/null || rc=$?
((rc == 1)) || fail "salsa serve passed sockets on 127.0.0.1:$other with --listen 127.0.0.2:$other exited $rc, want 1"
grep -qF "the sockets passed in LISTEN_FDS listen on 127.0.0.1:$other, not on --listen 127.0.0.2:$other" "$W/other.err" ||
  fail "the refusal doesn't name both addresses: $(tail -c 600 "$W/other.err")"

# 6. A port held by a script that exits is let go, unused.
gone=$(bash -c 'source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"; held_port')
for ((i = 0; i < 500; i++)); do # up to 5 s
  take tcp "$gone" && break
  sleep 0.01
done
((i < 500)) || fail "the port held by a script that exited ($gone) wasn't let go within 5 s"

# 7. login_start's PORT is held_port's in every check script.
if git -C "$REPO_ROOT" grep -nE '\bPORT=\$\(free_port\)' -- checks >"$W/lint"; then
  fail "a check takes PORT (login_start's, serve_at's) from free_port, not held_port: $(cat "$W/lint")"
fi

# 8. The same in the browser suite: the port a spec gives salsa serve's --listen, or the cluster's
# --front, is a heldPort() of its file (web/tests/e2e/app-held-port.ts), or 0.
python3 -I - "$REPO_ROOT" >"$W/lint-web" <<'PY' || fail "a browser spec starts salsa serve on a port picked and let go, not a heldPort(): $(cat "$W/lint-web")"
import re, subprocess, sys
root = sys.argv[1]
files = subprocess.run(["git", "-C", root, "ls-files", "web/tests/*.ts"], check=True, capture_output=True, text=True).stdout.split()
uses = re.compile(r"'--listen',\s*`[^`$]*:\$\{(\w+)|'--front',\s*String\((\w+)\)")
bad = []
for f in files:
    text = open(f"{root}/{f}", encoding="utf-8").read()
    for m in uses.finditer(text):
        name = m.group(1) or m.group(2)
        if not re.search(rf"\b{name}\s*=\s*\[?heldPort\(\)", text):
            bad.append(f"{f}:{text.count(chr(10), 0, m.start()) + 1}: {name}")
print("\n".join(bad))
sys.exit(1 if bad else 0)
PY
echo ok
