#!/usr/bin/env bash
# Gate 11: where salsa serve listens, black-box.
# - Flag errors exit 2: --dev beyond loopback (0.0.0.0, [::], a LAN address), and a --public-url
#   whose host is an IP address (IPv4, loopback, IPv6).
# - Login mode listens on 0.0.0.0: the startup line names it, /healthz and the API answer on
#   127.0.0.1, the self-signed certificate is served, and the edge warns that it serves beyond
#   loopback with it.
# - Login mode listens on [::], and answers on [::1].
# - On 127.0.0.1 there is no such warning.
# It runs in a private network namespace (netns.sh), whose lo has ::1: the reference machine's own
# network namespace has IPv6 disabled (net.ipv6.conf.lo.disable_ipv6 = 1), so [::1] isn't there to
# connect to.
set -euo pipefail
source "$REPO_ROOT/checks/11-passkeys-and-lan/netns.sh"
source "$REPO_ROOT/checks/11-passkeys-and-lan/lib.sh"
trap login_cleanup EXIT

for listen in 0.0.0.0:0 '[::]:0' 10.200.0.1:0; do
  serve_rc dev-wide --dev --listen "$listen"
  want_err dev-wide 2 loopback
done
for url in https://10.0.0.5:1 https://127.0.0.1:1 'https://[::1]:1' 'https://[fd00::5]:8443'; do
  serve_rc ip-url --listen 127.0.0.1:0 --public-url "$url"
  want_err ip-url 2 --public-url
done

fake_oidc "$W/login.toml"
WARNING='serving beyond loopback with the self-signed certificate'

# 0.0.0.0, with the self-signed certificate.
PORT=$(held_port 0.0.0.0)
PUBLIC=https://localhost:$PORT
serve_at "0.0.0.0:$PORT" "$W/login.toml"
[[ $SALSA_URL == "https://0.0.0.0:$PORT" ]] || fail "the startup line's url is $SALSA_URL, want https://0.0.0.0:$PORT"
[[ $(curl -sS -k "https://127.0.0.1:$PORT/healthz") == ok ]] || fail "/healthz didn't answer ok on 127.0.0.1:$PORT"
req GET /api/v1/me -H 'Sec-Fetch-Site: same-origin'
[[ $HTTP_STATUS == 401 ]] || fail "GET /api/v1/me answered $HTTP_STATUS without a session, want 401"
problem unauthenticated
[[ -f $STATE/tls/cert.pem ]] || fail "no self-signed certificate in $STATE/tls"
[[ $(served_sha256 127.0.0.1 "$PORT" localhost) == "$(pem_sha256 "$STATE/tls/cert.pem")" ]] ||
  fail "the server on 0.0.0.0 doesn't present the self-signed certificate"
log_has "$WARNING" || fail "no '$WARNING' warning on 0.0.0.0: $(tail -n 20 "$LOG_FILE")"
salsa_stop || fail "salsa serve on 0.0.0.0 didn't stop cleanly"

# [::], dual-stack.
PORT=$(held_port '[::]')
PUBLIC=https://localhost:$PORT
serve_at "[::]:$PORT" "$W/login.toml"
[[ $SALSA_URL == "https://[::]:$PORT" ]] || fail "the startup line's url is $SALSA_URL, want https://[::]:$PORT"
[[ $(curl -sS -k "https://[::1]:$PORT/healthz") == ok ]] || fail "/healthz didn't answer ok on [::1]:$PORT"
salsa_stop || fail "salsa serve on [::] didn't stop cleanly"

# Loopback: no warning.
PORT=$(held_port)
PUBLIC=https://localhost:$PORT
serve_at "127.0.0.1:$PORT" "$W/login.toml"
if log_has 'serving beyond loopback'; then fail "a loopback listener logged the beyond-loopback warning"; fi
salsa_stop || fail "salsa serve on 127.0.0.1 didn't stop cleanly"
echo ok
