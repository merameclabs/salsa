#!/usr/bin/env bash
# Gate 28: the QUIC endpoint from outside, black-box. `salsa serve --dev` with gate 00's hello
# target, which is never dialed; the certificate is read with `openssl s_client -quic`, which knows
# nothing of Salsa.
# - on, the default: the startup line's "webtransport" URL is on the TCP port; one UDP socket is
#   bound there, held by the supervisor and the edge and by no other child.
# - The certificate QUIC serves: its SHA-256 is the one hash a ticket response offers; ECDSA
#   P-256, X.509 v3; valid at most 14 days, with more than 12 left; not the HTTPS certificate; and
#   <state>/tls/ holds the HTTPS certificate and its key, and the node's QUIC secret (32 bytes,
#   0600, from which the stateless-reset and token keys derive): no QUIC certificate or key.
# - A restart on the same state directory: the same HTTPS certificate and QUIC secret, another
#   QUIC certificate.
# - With [tls]: HTTPS serves the configured certificate, and QUIC one of its own.
# - off: null in the startup line, no UDP socket, no "webtransport" in a ticket response, and the
#   dev client says the server offers none.
# - blackhole: a usage error without --dev; with it the socket is bound and a hash offered, and
#   QUIC answers nothing.
# - A value that isn't one of the three is a usage error.
# - A UDP port that is taken, on a named port: salsa serve still starts, with null in its startup
#   line, a warning in its log and no "webtransport" in a ticket response.
set -euo pipefail
source "$REPO_ROOT/checks/01-ssh-terminal/lib.sh"
source "$REPO_ROOT/checks/28-webtransport/lib.sh"
HELLO="$REPO_ROOT/checks/00-walking-skeleton/hello.toml"
BLOCKER=""
cleanup28() {
  [[ -z $BLOCKER ]] || kill "$BLOCKER" 2>/dev/null || true
  salsa_stop || true
}
trap cleanup28 EXIT

# What a child of salsa serve runs: the word after `salsa` in its command line.
role_of() { tr '\0' ' ' <"/proc/$1/cmdline" 2>/dev/null | awk '{ print $2 }'; }
startup() { jq -cR 'fromjson? | select(.event? == "listening")' "$SALSA_STATE/stdout" | head -n 1; }
logged() { grep -Eq -- "$1" "$SALSA_STATE/stderr"; }
# serve_rc NAME ARGS...: runs salsa serve to its end (10 s at most); its status in RC.
serve_rc() {
  local name=$1
  shift
  RC=0
  timeout 10 "$SALSA_BIN" serve "$@" --web-root "$REPO_ROOT/web/dist" >"$WT/$name.out" 2>"$WT/$name.err" </dev/null || RC=$?
  if grep -q '"event":"listening"' "$WT/$name.out"; then fail "$name: salsa serve started: $(cat "$WT/$name.out")"; fi
}

# --- on -------------------------------------------------------------------------------------------
salsa_start --config "$HELLO"
port=$(url_port "$SALSA_URL")
wt=$(wt_url)
[[ $wt == "https://127.0.0.1:$port/swp" ]] ||
  fail "the startup line's webtransport is '$wt', want https://127.0.0.1:$port/swp: $(startup)"
startup | jq -e 'keys_unsorted | index("webtransport") == (index("swp") + 1)' >/dev/null ||
  fail "\"webtransport\" doesn't follow \"swp\" in the startup line: $(startup)"

mapfile -t udp < <(udp_inodes "$port")
((${#udp[@]} == 1)) || fail "want one UDP socket on port $port, found ${#udp[@]}"
printf '%s\n' "${udp[0]}" | holds "$SALSA_PID" || fail "the supervisor doesn't hold the UDP socket"
edges=0
for k in $(kids "$SALSA_PID"); do
  r=$(role_of "$k")
  if [[ $r == edge ]]; then
    edges=$((edges + 1))
    printf '%s\n' "${udp[0]}" | holds "$k" || fail "the edge ($k) doesn't hold the UDP socket"
  elif printf '%s\n' "${udp[0]}" | holds "$k"; then
    fail "salsa serve's child $k ($r) holds the UDP socket"
  fi
done
((edges == 1)) || fail "salsa serve has $edges edge children"

issue t1 "$WT/k1.pem" "$SALSA_URL" hello
want t1 '.body | (keys == ["edge", "expires_at", "ticket", "webtransport"])
  and (.webtransport | keys == ["certificate_hashes"])
  and (.webtransport.certificate_hashes | length == 1 and (.[0] | test("^[0-9a-f]{64}$")))' "the ticket response"
H1=$HASH
quic_cert "$port" "$WT/q1.pem" || fail "openssl s_client -quic got no certificate from 127.0.0.1:$port"
[[ $(pem_sha256 "$WT/q1.pem") == "$H1" ]] ||
  fail "QUIC serves a certificate with SHA-256 $(pem_sha256 "$WT/q1.pem"); the ticket response offers $H1"
text=$(openssl x509 -in "$WT/q1.pem" -noout -text)
grep -q 'Version: 3 ' <<<"$text" || fail "the QUIC certificate isn't X.509 v3"
{ grep -q 'Public Key Algorithm: id-ecPublicKey' <<<"$text" && grep -q 'ASN1 OID: prime256v1' <<<"$text"; } ||
  fail "the QUIC certificate's key isn't ECDSA P-256: $(grep -E 'Public Key Algorithm|ASN1 OID' <<<"$text")"
read -r validity left < <(pem_seconds "$WT/q1.pem")
((validity <= 14 * 86400)) || fail "the QUIC certificate is valid for $validity s, over 14 days"
((left > 12 * 86400)) || fail "a new QUIC certificate has $left s left, want more than 12 days"
logged "webtransport certificate.*$H1" || fail "no 'webtransport certificate' log line with sha256 $H1"

tcp_cert "$port" "$WT/h1.pem" || fail "no HTTPS certificate from 127.0.0.1:$port"
HTTPS1=$(pem_sha256 "$WT/h1.pem")
[[ $HTTPS1 != "$H1" ]] || fail "QUIC serves the HTTPS certificate"
[[ $HTTPS1 == $(pem_sha256 "$SALSA_STATE/tls/cert.pem") ]] || fail "HTTPS doesn't serve <state>/tls/cert.pem"
files=$(find "$SALSA_STATE/tls" -mindepth 1 -printf '%P\n' | sort | paste -sd' ')
[[ $files == "cert.pem key.pem quic-secret" ]] ||
  fail "<state>/tls/ holds '$files', want cert.pem, key.pem and quic-secret alone"
[[ $(stat -c '%s %a' "$SALSA_STATE/tls/quic-secret") == "32 600" ]] ||
  fail "<state>/tls/quic-secret is $(stat -c '%s bytes, mode %a' "$SALSA_STATE/tls/quic-secret"), want 32 bytes, 0600"
SECRET1=$(sha256sum <"$SALSA_STATE/tls/quic-secret")

# --- a restart: the HTTPS certificate stays, QUIC's is new -----------------------------------------
salsa_stop || fail "salsa serve didn't stop cleanly"
SALSA_KEEP_STATE=1 salsa_start --config "$HELLO"
port=$(url_port "$SALSA_URL")
issue t2 "$WT/k1.pem" "$SALSA_URL" hello
[[ $HASH =~ ^[0-9a-f]{64}$ && $HASH != "$H1" ]] || fail "after a restart the offered hash is '$HASH' (before: $H1)"
quic_cert "$port" "$WT/q2.pem" || fail "no QUIC certificate after the restart"
[[ $(pem_sha256 "$WT/q2.pem") == "$HASH" ]] || fail "after the restart QUIC doesn't serve the offered certificate"
tcp_cert "$port" "$WT/h2.pem" || fail "no HTTPS certificate after the restart"
[[ $(pem_sha256 "$WT/h2.pem") == "$HTTPS1" ]] || fail "the HTTPS certificate changed across a restart"
[[ $(sha256sum <"$SALSA_STATE/tls/quic-secret") == "$SECRET1" ]] || fail "the QUIC secret changed across a restart"
salsa_stop || fail "salsa serve didn't stop cleanly"

# --- with [tls]: HTTPS serves the configured certificate, QUIC its own -----------------------------
made=$("$DEV" testenv cert --dir "$WT/ca" --name localhost --ip 127.0.0.1) || fail "salsa-dev testenv cert failed"
{
  printf '[tls]\ncert_file = "%s"\nkey_file = "%s"\n\n' "$(jq -r .cert_file <<<"$made")" "$(jq -r .key_file <<<"$made")"
  cat "$HELLO"
} >"$WT/tls.toml"
salsa_start --config "$WT/tls.toml"
port=$(url_port "$SALSA_URL")
issue t3 "$WT/k1.pem" "$SALSA_URL" hello
tcp_cert "$port" "$WT/h3.pem" || fail "no HTTPS certificate with [tls]"
[[ $(pem_sha256 "$WT/h3.pem") == $(jq -r .sha256 <<<"$made") ]] || fail "HTTPS doesn't serve [tls]'s certificate"
quic_cert "$port" "$WT/q3.pem" || fail "no QUIC certificate with [tls]"
[[ $(pem_sha256 "$WT/q3.pem") == "$HASH" && $HASH != $(jq -r .sha256 <<<"$made") ]] ||
  fail "with [tls], QUIC serves $(pem_sha256 "$WT/q3.pem"); offered $HASH; [tls]'s is $(jq -r .sha256 <<<"$made")"
salsa_stop || fail "salsa serve didn't stop cleanly"

# --- off ------------------------------------------------------------------------------------------
salsa_start --config "$HELLO" --webtransport off
port=$(url_port "$SALSA_URL")
startup | jq -e 'has("webtransport") and .webtransport == null' >/dev/null ||
  fail "with --webtransport off the startup line is $(startup)"
[[ -z $(udp_inodes "$port") ]] || fail "with --webtransport off a UDP socket is bound to port $port"
issue t4 "$WT/k1.pem" "$SALSA_URL" hello
want t4 '.body | keys == ["edge", "expires_at", "ticket"]' "the ticket response with --webtransport off"
rc=0
"$DEV" probe hello --url "$SALSA_SWP" --insecure --target hello --count 1 --transport webtransport --json \
  >"$WT/off-probe.out" 2>"$WT/off-probe.err" </dev/null || rc=$?
((rc != 0)) || fail "the dev client connected over WebTransport to a server with --webtransport off"
grep -q 'offers no WebTransport' "$WT/off-probe.err" ||
  fail "the dev client's error doesn't say the server offers no WebTransport: $(tail -c 300 "$WT/off-probe.err")"
salsa_stop || fail "salsa serve didn't stop cleanly"

# --- blackhole, and a value that isn't one of the three --------------------------------------------
serve_rc bh-login --listen 127.0.0.1:0 --state-dir "$WT/bh-login" --webtransport blackhole
((RC == 2)) || fail "--webtransport blackhole without --dev exited $RC, want 2: $(tail -n 5 "$WT/bh-login.err")"
grep -q -- '--webtransport blackhole needs --dev' "$WT/bh-login.err" ||
  fail "no '--webtransport blackhole needs --dev' in: $(tail -n 5 "$WT/bh-login.err")"
serve_rc bad --dev --listen 127.0.0.1:0 --state-dir "$WT/bad" --webtransport sometimes
((RC == 2)) || fail "--webtransport sometimes exited $RC, want 2"

salsa_start --config "$HELLO" --webtransport blackhole
port=$(url_port "$SALSA_URL")
[[ $(wt_url) == "https://127.0.0.1:$port/swp" ]] || fail "with blackhole the startup line is $(startup)"
mapfile -t udp < <(udp_inodes "$port")
((${#udp[@]} == 1)) || fail "with blackhole, want one UDP socket on port $port, found ${#udp[@]}"
issue t5 "$WT/k1.pem" "$SALSA_URL" hello
[[ $HASH =~ ^[0-9a-f]{64}$ ]] || fail "with blackhole the ticket response offers no hash"
if quic_cert "$port" "$WT/q5.pem"; then fail "with blackhole, QUIC answered a handshake"; fi
logged 'webtransport blackhole' || fail "no 'webtransport blackhole' log line"
salsa_stop || fail "salsa serve didn't stop cleanly"

# --- a UDP port that is taken ----------------------------------------------------------------------
# A port whose UDP side this script holds and whose TCP side is free.
python3 -I -c '
import socket, time
while True:
    u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    u.bind(("127.0.0.1", 0))
    port = u.getsockname()[1]
    t = socket.socket()
    try:
        t.bind(("127.0.0.1", port))
    except OSError:
        u.close()
        continue
    t.close()
    break
print(port, flush=True)
time.sleep(120)' >"$WT/blocker.out" 2>"$WT/blocker.err" &
BLOCKER=$!
taken=""
for ((i = 0; i < 500; i++)); do # up to 5 s
  taken=$(head -n 1 "$WT/blocker.out" 2>/dev/null) && [[ -n $taken ]] && break
  sleep 0.01
done
[[ $taken =~ ^[0-9]+$ ]] || fail "no UDP port was taken: $(cat "$WT/blocker.err")"
SALSA_LISTEN="127.0.0.1:$taken" salsa_start --config "$HELLO"
[[ $SALSA_URL == "https://127.0.0.1:$taken" ]] || fail "salsa serve listens at $SALSA_URL, not on port $taken"
startup | jq -e 'has("webtransport") and .webtransport == null' >/dev/null ||
  fail "with its UDP port taken, the startup line is $(startup)"
logged 'WebTransport is off: UDP' || fail "no 'WebTransport is off: UDP …' warning: $(tail -n 5 "$SALSA_STATE/stderr")"
issue t6 "$WT/k1.pem" "$SALSA_URL" hello
want t6 '.body | keys == ["edge", "expires_at", "ticket"]' "the ticket response with the UDP port taken"
salsa_stop || fail "salsa serve didn't stop cleanly"
kill "$BLOCKER" 2>/dev/null || true
BLOCKER=""

trap - EXIT
echo "ok: the UDP socket, the certificate and its hash, [tls], a restart, off, blackhole and a taken port"
