#!/usr/bin/env bash
# Gate 10: cross-site and CSRF probes on login mode, with a valid session cookie.
# - Sec-Fetch-Site: `same-origin` passes everywhere it is checked, `none` only for GETs, and
#   `same-site`, `cross-site` and a missing header are 403 with the envelope (with the contract's
#   problem for its operations: `me` and `target_list`, the old page's /api/session and
#   /api/targets).
# - Refused sign-outs leave the user signed in; the callback takes any Sec-Fetch-Site.
# - /swp: browsers send no Sec-Fetch-Site on WebSocket handshakes, so Origin decides: only the
#   public origin upgrades (101), and an explicit cross-site Sec-Fetch-Site is refused too.
set -euo pipefail
source "$REPO_ROOT/checks/10-identity/lib.sh"
trap login_cleanup EXIT
login_env
J=$W/alice.jar
sign_in "$J" alice@example.test

# sfs METHOD PATH VALUE: the request with Sec-Fetch-Site VALUE ("missing" sends none).
sfs() {
  local args=(-b "$J")
  [[ $3 != missing ]] && args+=(-H "Sec-Fetch-Site: $3")
  [[ $1 == POST ]] && args+=(-d '')
  req "$1" "$2" "${args[@]}"
}
signed_in() {
  req GET /api/v1/me -b "$J" -H 'Sec-Fetch-Site: same-origin'
  [[ $HTTP_STATUS == 200 ]] || fail "$1: alice is no longer signed in ($HTTP_STATUS)"
}

for p in /api/v1/targets /api/v1/me; do
  for v in same-origin none; do
    sfs GET "$p" "$v"
    [[ $HTTP_STATUS == 200 ]] || fail "GET $p with Sec-Fetch-Site $v answered $HTTP_STATUS, want 200"
  done
  for v in same-site cross-site missing; do
    sfs GET "$p" "$v"
    [[ $HTTP_STATUS == 403 ]] || fail "GET $p with Sec-Fetch-Site $v answered $HTTP_STATUS, want 403"
    problem forbidden
  done
done

for v in same-origin none; do
  sfs GET /auth/oidc/start "$v"
  [[ $HTTP_STATUS == 303 ]] || fail "GET /auth/oidc/start with Sec-Fetch-Site $v answered $HTTP_STATUS, want 303"
done
for v in same-site cross-site missing; do
  sfs GET /auth/oidc/start "$v"
  [[ $HTTP_STATUS == 403 ]] || fail "GET /auth/oidc/start with Sec-Fetch-Site $v answered $HTTP_STATUS, want 403"
done

# The callback is a cross-site navigation by nature: never 403 (here, no flow: login_expired).
for v in cross-site same-site missing; do
  sfs GET "/auth/oidc/callback?code=x&state=y" "$v"
  [[ $HTTP_STATUS == 303 && $(header location) == "/?login_error=login_expired" ]] ||
    fail "the callback with Sec-Fetch-Site $v answered $HTTP_STATUS to '$(header location)'"
done

for v in none same-site cross-site missing; do
  sfs POST /auth/logout "$v"
  [[ $HTTP_STATUS == 403 ]] || fail "POST /auth/logout with Sec-Fetch-Site $v answered $HTTP_STATUS, want 403"
  envelope forbidden
  signed_in "a refused sign-out ($v)"
done

# ws ORIGIN [SFS] [JAR]: an upgrade request to /swp ("-" sends no Origin) with JAR's session
# cookie; prints the status. It reads the status line and hangs up: an upgraded connection stays
# open, and curl waited out its --max-time (3 s) at each of the three 101s, 9 of the check's 10 s.
# 000 when no status line came within 10 s.
ws() {
  local jar=${3:-$J} session=""
  [[ -f $jar ]] && session=$(cookie "$jar" __Host-salsa_session)
  python3 -I - "$PORT" "$1" "${2:-}" "$session" <<'PY'
import socket
import ssl
import sys

port, origin, sfs, session = sys.argv[1:5]
head = [
    "GET /swp HTTP/1.1",
    f"Host: localhost:{port}",
    "Connection: Upgrade",
    "Upgrade: websocket",
    "Sec-WebSocket-Version: 13",
    "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==",
]
if origin != "-":
    head.append(f"Origin: {origin}")
if sfs:
    head.append(f"Sec-Fetch-Site: {sfs}")
if session:
    head.append(f"Cookie: __Host-salsa_session={session}")
ctx = ssl.create_default_context()
ctx.check_hostname = False
ctx.verify_mode = ssl.CERT_NONE
ctx.set_alpn_protocols(["http/1.1"])
got = b""
try:
    with socket.create_connection(("127.0.0.1", int(port)), timeout=10) as raw:
        with ctx.wrap_socket(raw, server_hostname="localhost") as s:
            s.sendall(("\r\n".join(head) + "\r\n\r\n").encode())
            while b"\r\n" not in got:
                chunk = s.recv(4096)
                if not chunk:
                    break
                got += chunk
except OSError:
    pass
status = got.split(b"\r\n", 1)[0].split()
print(status[1].decode() if len(status) > 1 and status[0] == b"HTTP/1.1" else "000")
PY
}
for o in https://evil.example https://localhost:1 "http://localhost:$PORT" -; do
  got=$(ws "$o")
  [[ $got == 403 ]] || fail "/swp with Origin $o answered $got, want 403"
done
got=$(ws "$PUBLIC" cross-site)
[[ $got == 403 ]] || fail "/swp with Sec-Fetch-Site cross-site answered $got, want 403"
got=$(ws "$PUBLIC" same-site)
[[ $got == 403 ]] || fail "/swp with Sec-Fetch-Site same-site answered $got, want 403"
got=$(ws "$PUBLIC")
[[ $got == 101 ]] || fail "/swp with the public Origin and no Sec-Fetch-Site answered $got, want 101"
got=$(ws "$PUBLIC" same-origin)
[[ $got == 101 ]] || fail "/swp with Sec-Fetch-Site same-origin answered $got, want 101"
# Without a session the upgrade succeeds: a ticket in the first frame authorizes SWP, not the
# cookie, and gate 12's tickets.handshake checks that a ticketless Hello is refused.
got=$(ws "$PUBLIC" "" "$W/none.jar")
[[ $got == 101 ]] || fail "/swp without a session answered $got, want 101"

signed_in "after the probes"
echo ok
